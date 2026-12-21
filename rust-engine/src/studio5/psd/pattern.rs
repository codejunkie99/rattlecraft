//! Patterns: the document blocks `Patt`, `Pat2` and `Pat3`.

use std::sync::Arc;

use super::bytes::{Blob, Put, Reader};
use super::codec::{self, Compression};
use super::color::Space;
use super::model::{Mode, Rect};
use crate::rt_core::raster::Surface;
use crate::studio5::compositor::style::PatternFill;
use crate::studio5::descriptor::{Descriptor, Item};

/// The largest side of a pattern that the engine draws.
const MAX_SIDE: usize = 16_384;
/// The number of color channels in the array list of each file from Photoshop.
const CHANNELS: usize = 24;

#[derive(Clone, Debug)]
pub struct Pattern {
    pub id: String,
    pub name: String,
    /// `None` when the engine cannot read the pixels.
    pub tile: Option<Arc<Surface>>,
}

/// Reads all patterns of a block. Damaged data ends the list.
pub fn parse(data: &[u8]) -> Vec<Pattern> {
    let mut out = Vec::new();
    let mut r = Reader::new(data);
    while r.remaining() > 12 {
        let Ok(n) = r.length(false) else { break };
        let Ok(body) = r.take(n) else { break };
        // The specification says that patterns start at a multiple of 4.
        let pad = n.next_multiple_of(4) - n;
        let _ = r.skip(pad.min(r.remaining()));
        match read(body) {
            Ok(p) => out.push(p),
            Err(_) => break,
        }
    }
    out
}

fn read(body: &[u8]) -> Result<Pattern, String> {
    let mut r = Reader::new(body);
    if r.u32()? != 1 {
        return Err("the version of the pattern is unknown".into());
    }
    let mode = Mode::from_code(r.u32()? as u16);
    r.skip(4)?;
    let name = r.unicode()?;
    let id = super::bytes::from_code_page(r.pascal(1)?);
    let mut palette = Vec::new();
    if mode == Some(Mode::Indexed) {
        palette = r.take(768)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        r.skip(4)?;
    }
    let tile = mode.and_then(|m| read_tile(&mut r, m, palette).ok()).map(Arc::new);
    Ok(Pattern { id, name, tile })
}

fn read_tile(r: &mut Reader, mode: Mode, palette: Vec<[u8; 3]>) -> Result<Surface, String> {
    r.skip(8)?;
    let area = Rect::read(r)?;
    let (w, h) = (area.width(), area.height());
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err("the size of the pattern is not valid".into());
    }
    let channels = r.u32()? as usize;
    let mut planes: Vec<Vec<u8>> = Vec::new();
    let mut depth = 8;
    // Two more arrays follow the color channels: the user mask and the transparency.
    for _ in 0..channels.min(56) + 2 {
        if r.at_end() || r.u32()? == 0 {
            continue;
        }
        let n = r.length(false)?;
        if n == 0 {
            continue;
        }
        let mut a = Reader::new(r.take(n)?);
        a.skip(4)?;
        let rect = Rect::read(&mut a)?;
        depth = a.u16()?;
        let method = a.u8()? as u16;
        if (rect.width(), rect.height()) != (w, h) || !matches!(depth, 1 | 8 | 16 | 32) {
            return Err("the pattern has a channel with another size".into());
        }
        let data = a.rest();
        // The specification names the method 1 "ZIP". The files have PackBits data.
        let plane = codec::decode(Compression::from_code(method)?, data, w, h, depth, false)
            .or_else(|e| if method == 1 { codec::decode(Compression::Zip, data, w, h, depth, false) } else { Err(e) })?;
        planes.push(plane);
        if planes.len() > 6 {
            break;
        }
    }
    let colors = mode.colors(3);
    if planes.len() < colors {
        return Err("the pattern has too few channels".into());
    }
    let alpha = if planes.len() > colors { planes.pop() } else { None };
    planes.truncate(colors);
    let space = Space { mode: Some(mode), palette, ..Default::default() };
    let planes: Vec<_> = planes.into_iter().map(Some).collect();
    let mut s = Surface::blank(w as u32, h as u32);
    s.data = space.to_pixels(&planes, alpha.as_deref(), w * h, w, depth).rgba;
    Ok(s)
}

/// One pattern in RGB with 8 bits, with its length and its pad bytes.
pub fn write(id: &str, name: &str, tile: &Surface) -> Vec<u8> {
    let (w, h) = (tile.w as usize, tile.h as usize);
    let area = Rect::new(0, 0, w as i32, h as i32);
    let plane = |c: usize| -> Vec<u8> { tile.data.chunks_exact(4).map(|p| p[c]).collect() };
    let mut list = Vec::new();
    area.write(&mut list);
    Put::u32(&mut list, CHANNELS as u32);
    let transparent = tile.data.chunks_exact(4).any(|p| p[3] != 255);
    for i in 0..CHANNELS + 2 {
        let plane = match i {
            0..=2 => plane(i),
            i if i == CHANNELS + 1 && transparent => plane(3),
            _ => {
                Put::u32(&mut list, 0);
                continue;
            }
        };
        let packed = codec::encode_with_code(Compression::Rle, &plane, w, h, 8, false);
        Put::u32(&mut list, 1);
        Put::u32(&mut list, (4 + 16 + 2 + 1 + packed.len() - 2) as u32);
        Put::u32(&mut list, 8);
        area.write(&mut list);
        Put::u16(&mut list, 8);
        // The method has 1 byte here, not 2.
        list.put(&packed[1..]);
    }
    let mut body = Vec::with_capacity(list.len() + 200);
    Put::u32(&mut body, 1);
    Put::u32(&mut body, Mode::Rgb.code() as u32);
    Put::u16(&mut body, h as u16);
    Put::u16(&mut body, w as u16);
    body.unicode_z(name);
    body.pascal(id.as_bytes(), 1);
    Put::u32(&mut body, 3);
    Put::u32(&mut body, list.len() as u32);
    body.put(&list);
    let mut out = Vec::with_capacity(body.len() + 8);
    Put::u32(&mut out, body.len() as u32);
    out.put(&body);
    out.pad(0, 4);
    out
}

/// All patterns of a document. The writer adds the patterns that the file does not have.
#[derive(Clone, Debug, Default)]
pub struct Patterns {
    pub list: Vec<Pattern>,
    /// The index of the first pattern that is not in the file.
    pub known: usize,
}

impl Patterns {
    pub fn read<'a>(blocks: impl Iterator<Item = &'a Blob>) -> Self {
        let list: Vec<Pattern> = blocks.flat_map(|b| parse(b)).collect();
        Self { known: list.len(), list }
    }

    /// Reads the pattern keys of an overlay, of a stroke or of a fill layer.
    pub fn fill_from(&self, d: &Descriptor) -> Option<PatternFill> {
        let p = d.descriptor("Ptrn")?;
        let id = p.text("Idnt").unwrap_or("");
        let found = self.list.iter().find(|p| p.id == id && !id.is_empty());
        let n = |d: &Descriptor, k: &str| d.number(k).map(|v| v as f32).filter(|v| v.is_finite());
        let phase = d.descriptor("phase");
        Some(PatternFill {
            name: p.text("Nm  ").or(found.map(|p| p.name.as_str())).unwrap_or("").to_string(),
            tile: found.and_then(|p| p.tile.clone()),
            scale: n(d, "Scl ").unwrap_or(100.0) / 100.0,
            offset: phase.map_or((0.0, 0.0), |p| (n(p, "Hrzn").unwrap_or(0.0), n(p, "Vrtc").unwrap_or(0.0))),
            link_with_layer: d.bool("Algn").or(d.bool("Lnkd")).unwrap_or(true),
        })
    }

    /// Adds the keys that [`Patterns::fill_from`] reads. `link` is the key of the option "link
    /// with layer": `Algn` or `Lnkd`.
    pub fn fill_to(&mut self, d: Descriptor, p: &PatternFill, link: &str) -> Descriptor {
        let id = self.id_of(p);
        let phase = Descriptor::new("Pnt ")
            .with("Hrzn", Item::Double(p.offset.0 as f64))
            .with("Vrtc", Item::Double(p.offset.1 as f64));
        d.with(
            "Ptrn",
            Item::Descriptor(Descriptor::new("Ptrn").with("Nm  ", Item::Text(p.name.clone())).with("Idnt", Item::Text(id))),
        )
        .with("Scl ", super::gradient::percent(p.scale))
        .with(link, Item::Bool(p.link_with_layer))
        .with("phase", Item::Descriptor(phase))
    }

    /// The id of a pattern. A pattern that is not in the list gets an id from its pixels and is
    /// added.
    fn id_of(&mut self, p: &PatternFill) -> String {
        let same = |q: &&Pattern| match (&q.tile, &p.tile) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || (a.w, a.h) == (b.w, b.h) && a.data == b.data,
            (None, None) => true,
            _ => false,
        };
        if let Some(q) = self.list.iter().filter(|q| q.name == p.name).find(same).or_else(|| {
            self.list.iter().filter(|q| q.tile.is_some()).find(same)
        }) {
            return q.id.clone();
        }
        let Some(tile) = &p.tile else { return String::new() };
        let id = unique_id(&tile.data, tile.w as u64);
        self.list.push(Pattern { id: id.clone(), name: p.name.clone(), tile: Some(tile.clone()) });
        id
    }
}

/// An id in the form of a UUID from the FNV-1a hash of some bytes. The same content gives the
/// same id, so an export has the same bytes each time.
pub fn unique_id(data: &[u8], seed: u64) -> String {
    let mut h = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128 ^ seed as u128;
    for &b in data {
        h = (h ^ b as u128).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    // The version and the variant of a UUID from a hash.
    h = h & !(0xf << 76) & !(0x3 << 62) | 0x8 << 76 | 0x2 << 62;
    let s = format!("{h:032x}");
    format!("{}-{}-{}-{}-{}", &s[..8], &s[8..12], &s[12..16], &s[16..20], &s[20..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn tile(alpha: u8) -> Surface {
        let mut s = Surface::new(5, 3, Rgba8::white());
        for (i, v) in s.data.iter_mut().enumerate() {
            *v = if i % 4 == 3 { 255 - (i % 3) as u8 * alpha } else { (i * 7) as u8 };
        }
        s
    }

    #[test]
    fn a_pattern_returns_to_the_same_pixels() {
        for alpha in [0, 90] {
            let t = tile(alpha);
            let mut data = write("id-1", "Größe", &t);
            data.extend(write("id-2", "b", &tile(1)));
            assert_eq!(data.len() % 4, 0);
            let list = parse(&data);
            assert_eq!((list.len(), list[0].id.as_str(), list[0].name.as_str()), (2, "id-1", "Größe"));
            assert_eq!(list[0].tile.as_ref().unwrap().data, t.data);
            for n in 0..data.len() {
                let _ = parse(&data[..n]);
            }
            for i in 0..data.len() {
                let mut bad = data.clone();
                bad[i] = 0xff;
                let _ = parse(&bad);
            }
        }
    }

    #[test]
    fn a_new_pattern_gets_an_id_from_its_pixels() {
        let mut p = Patterns { list: vec![Pattern { id: "a".into(), name: "A".into(), tile: Some(Arc::new(tile(0))) }], known: 1 };
        let mut fill = PatternFill { name: "A".into(), tile: Some(Arc::new(tile(0))), scale: 1.0, offset: (1.0, 2.0), link_with_layer: true };
        let d = p.fill_to(Descriptor::new("null"), &fill, "Algn");
        assert_eq!(d.descriptor("Ptrn").unwrap().text("Idnt"), Some("a"));
        fill.tile = Some(Arc::new(tile(9)));
        let d = p.fill_to(Descriptor::new("null"), &fill, "Algn");
        assert_eq!(p.list.len(), 2);
        let back = p.fill_from(&d).unwrap();
        assert_eq!(back.tile.unwrap().data, fill.tile.as_ref().unwrap().data);
        assert_eq!((back.offset, back.scale, back.link_with_layer), ((1.0, 2.0), 1.0, true));
        let id = &p.list[1].id;
        assert_eq!((id.len(), &id[14..15]), (36, "8"));
        assert_eq!(p.fill_to(Descriptor::new("null"), &fill, "Algn"), d);
    }
}
