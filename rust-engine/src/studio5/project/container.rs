//! The byte format of a `.rcraft` file.
//!
//! The file starts with the base data: format `RCRF` version 1 with uncompressed layers. All
//! versions of the program can read this part, and they ignore the bytes after it. The trailer
//! follows the base data. It contains named blocks with the state that the base data cannot
//! store. All numbers are little-endian.
//!
//! ```text
//! trailer header   "RCRFTRLR", u32 version, u32 number of blocks, u64 length of the base data,
//!                  u32 CRC-32 of the base data, u32 CRC-32 of the 28 bytes above
//! block            "CHNK", u16 length of the name, u16 method (0 stored, 1 zlib),
//!                  u64 length of the content, u64 length of the stored data,
//!                  u32 CRC-32 of the stored data, u32 CRC-32 of the 28 bytes above and the name,
//!                  name in UTF-8, stored data
//! end              "TEND", u32 number of blocks, u32 CRC-32 of the 8 bytes above
//! ```
//!
//! Each part has its own checksum. So the reader finds the exact block that is damaged, gives a
//! warning, and reads all other blocks.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::ops::Range;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use rayon::prelude::*;

use crate::rt_core::color::{BlendMode, PixelFormat, Rgba8};
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::Chunk;

pub const BASE_MAGIC: &[u8; 4] = b"RCRF";
const BASE_VERSION: u32 = 1;
const BASE_HEADER: usize = 28;
/// An old reader refuses files with more layers than this.
pub const MAX_BASE_LAYERS: usize = 1024;
/// Positions outside this range have no meaning, and they could overflow 32-bit calculations.
pub const MAX_POSITION: i32 = 1 << 20;

const TRAILER_MAGIC: &[u8; 8] = b"RCRFTRLR";
const TRAILER_VERSION: u32 = 1;
const TRAILER_HEADER: usize = 32;
const BLOCK_MAGIC: &[u8; 4] = b"CHNK";
const BLOCK_HEADER: usize = 32;
const END_MAGIC: &[u8; 4] = b"TEND";
const END_LEN: usize = 12;
const MAX_NAME: usize = 1024;
const STORED: u16 = 0;
const ZLIB: u16 = 1;
/// The reader stops after this number of damaged headers, so a bad file cannot take minutes.
const MAX_DAMAGED_HEADERS: usize = 1000;
/// Zlib cannot make data smaller than 1/1032. A larger ratio in a header is not valid.
const MAX_RATIO: u64 = 1032;
/// The largest content of all blocks together.
const MAX_CONTENT: u64 = 8 << 30;

fn crc(parts: &[&[u8]]) -> u32 {
    let mut c = flate2::Crc::new();
    for p in parts {
        c.update(p);
    }
    c.sum()
}

/// Reads little-endian numbers. All functions return `None` after the end of the data.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let out = self.data.get(self.at..end)?;
        self.at = end;
        Some(out)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }
}

/// Writes an image buffer with its size. A buffer with a wrong length is repaired, because an
/// old reader refuses the complete file when one size is zero.
fn write_plane(out: &mut Vec<u8>, w: u32, h: u32, channels: usize, data: &[u8]) {
    let (w, h, data) = if w == 0 || h == 0 { (1, 1, &[][..]) } else { (w, h, data) };
    let len = w as usize * h as usize * channels;
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&data[..data.len().min(len)]);
    out.resize(out.len() + len.saturating_sub(data.len()), 0);
}

/// Writes layers in the base format.
pub fn write_layers(out: &mut Vec<u8>, layers: &[Layer]) {
    for l in layers {
        out.extend_from_slice(&l.id.to_le_bytes());
        let flags = [l.flags.visible, l.flags.clipped, l.has_mask, l.has_pixels].map(u8::from);
        out.extend_from_slice(&[l.kind.to_u8(), l.blend.to_u8(), l.opacity, l.fill_opacity]);
        out.extend_from_slice(&flags);
        out.extend_from_slice(&l.offset_x.to_le_bytes());
        out.extend_from_slice(&l.offset_y.to_le_bytes());
        out.extend_from_slice(&(l.name.len() as u32).to_le_bytes());
        out.extend_from_slice(&l.name);
        if l.has_pixels {
            write_plane(out, l.pixels.w, l.pixels.h, 4, &l.pixels.data);
        }
        if l.has_mask {
            write_plane(out, l.mask.w, l.mask.h, 1, &l.mask.data);
        }
    }
}

/// The base data of a document. Only the first 1024 layers are in the base data.
pub fn write_base(doc: &Document) -> Vec<u8> {
    let layers = &doc.layers[..doc.layers.len().min(MAX_BASE_LAYERS)];
    let size: usize = layers.iter().map(|l| 64 + l.name.len() + l.pixels.data.len() + l.mask.data.len()).sum();
    let mut out = Vec::with_capacity(BASE_HEADER + size);
    out.extend_from_slice(BASE_MAGIC);
    for v in [BASE_VERSION, doc.w, doc.h, doc.ppi, layers.len() as u32, doc.active_layer.min(layers.len().saturating_sub(1)) as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    write_layers(&mut out, layers);
    out
}

/// One image buffer of the base format: width, height and the position of the data.
struct PlaneInfo {
    w: u32,
    h: u32,
    data: Range<usize>,
}

struct LayerRecord {
    layer: Layer,
    pixels: Option<PlaneInfo>,
    mask: Option<PlaneInfo>,
}

fn read_plane(r: &mut Reader, channels: u64) -> Result<PlaneInfo, &'static str> {
    const END: &str = "the file is cut off";
    let (w, h) = (r.u32().ok_or(END)?, r.u32().ok_or(END)?);
    let len = r.u32().ok_or(END)? as usize;
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err("the image size is not valid");
    }
    if w as u64 * h as u64 * channels != len as u64 {
        return Err("the length of the image data is not valid");
    }
    let start = r.at;
    r.bytes(len).ok_or(END)?;
    Ok(PlaneInfo { w, h, data: start..r.at })
}

fn read_layer(r: &mut Reader) -> Result<LayerRecord, &'static str> {
    const END: &str = "the file is cut off";
    let id = r.u32().ok_or(END)?;
    let [kind, blend, opacity, fill_opacity, visible, clipped, has_mask, has_pixels] = r.array().ok_or(END)?;
    let position = |v: u32| (v as i32).clamp(-MAX_POSITION, MAX_POSITION);
    let (x, y) = (position(r.u32().ok_or(END)?), position(r.u32().ok_or(END)?));
    let name_len = r.u32().ok_or(END)? as usize;
    let mut layer = Layer::new_raster(id, r.bytes(name_len).ok_or(END)?, 1, 1, Rgba8::transparent());
    (layer.kind, layer.blend) = (LayerKind::from_u8(kind), BlendMode::from_u8(blend));
    (layer.opacity, layer.fill_opacity) = (opacity, fill_opacity);
    (layer.flags.visible, layer.flags.clipped) = (visible != 0, clipped != 0);
    (layer.has_mask, layer.has_pixels) = (has_mask != 0, has_pixels != 0);
    (layer.offset_x, layer.offset_y) = (x, y);
    let pixels = if layer.has_pixels { Some(read_plane(r, 4)?) } else { None };
    let mask = if layer.has_mask { Some(read_plane(r, 1)?) } else { None };
    Ok(LayerRecord { layer, pixels, mask })
}

/// Reads `count` layers. The function checks all sizes before it copies the first pixel.
pub fn read_layers(data: &[u8], start: usize, count: usize) -> Result<(Vec<Layer>, usize), String> {
    let mut r = Reader { data, at: start };
    let mut records = Vec::new();
    for i in 0..count {
        records.push(read_layer(&mut r).map_err(|e| format!("Layer {} of {count} is damaged: {e}", i + 1))?);
    }
    let layers = records
        .into_par_iter()
        .map(|mut rec| {
            if let Some(p) = rec.pixels {
                rec.layer.pixels = Surface { w: p.w, h: p.h, fmt: PixelFormat::rgba8(), data: data[p.data].to_vec() };
            }
            if let Some(m) = rec.mask {
                rec.layer.mask = Mask8 { w: m.w, h: m.h, data: data[m.data].to_vec() };
            }
            rec.layer
        })
        .collect();
    Ok((layers, r.at))
}

/// Reads the base data. Returns the document and the length of the base data.
pub fn read_base(data: &[u8]) -> Result<(Document, usize), String> {
    let mut r = Reader { data, at: 0 };
    if r.bytes(4) != Some(BASE_MAGIC) {
        return Err("This is not a RattleCraft project file".into());
    }
    let mut next = || r.u32().ok_or("The project file is cut off");
    let (version, w, h, ppi, count, active) = (next()?, next()?, next()?, next()?, next()?, next()?);
    if version != BASE_VERSION {
        return Err(format!("The project file has the unknown version {version}"));
    }
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(format!("The document size {w} x {h} is not valid"));
    }
    if count as usize > MAX_BASE_LAYERS {
        return Err(format!("The project file has too many layers ({count})"));
    }
    let (layers, end) = read_layers(data, BASE_HEADER, count as usize)?;
    let mut doc = Document::new(1, 1, Rgba8::transparent());
    (doc.w, doc.h, doc.ppi, doc.layers) = (w, h, ppi, layers);
    doc.active_layer = if (active as usize) < doc.layers.len() { active as usize } else { 0 };
    repair_ids(&mut doc);
    Ok((doc, end))
}

/// Reads the document of a project file without the blocks of the trailer. Code that needs only
/// the layers must use this function and not the generated `decode_rcraft`: that decoder reserves
/// memory for the size in the header before it looks at the length of the file. The layers in the
/// file are not compressed, so here each size must agree with the bytes that are really there.
pub fn read_document(data: &[u8]) -> Result<Document, String> {
    read_base(data).map(|(doc, _)| doc)
}

/// Gives each layer an id that no other layer has, and sets the next free id. The program
/// connects data to layers with these ids. Returns the number of changed layers.
pub fn repair_ids(doc: &mut Document) -> usize {
    // The last ids are not usable, because the program needs free ids for new layers.
    const MAX_ID: u32 = u32::MAX - (1 << 20);
    let mut seen = HashSet::new();
    let valid: Vec<bool> = doc.layers.iter().map(|l| l.id != 0 && l.id < MAX_ID && seen.insert(l.id)).collect();
    let mut next = seen.iter().max().map_or(1, |id| id + 1).max(doc.next_layer_id.min(MAX_ID));
    for (layer, _) in doc.layers.iter_mut().zip(&valid).filter(|(_, ok)| !**ok) {
        layer.id = next;
        next += 1;
    }
    doc.next_layer_id = next;
    valid.iter().filter(|ok| !**ok).count()
}

fn compress(data: &[u8]) -> (u16, Vec<u8>) {
    let mut e = ZlibEncoder::new(Vec::with_capacity(data.len() / 4 + 64), Compression::new(3));
    match e.write_all(data).and_then(|()| e.finish()) {
        Ok(z) if z.len() < data.len() => (ZLIB, z),
        _ => (STORED, data.to_vec()),
    }
}

/// Adds the trailer to the base data in `out`.
pub fn write_trailer(out: &mut Vec<u8>, blocks: &[Chunk]) {
    let stored: Vec<(u16, Vec<u8>)> = blocks.par_iter().map(|c| compress(&c.data)).collect();
    out.reserve(TRAILER_HEADER + END_LEN + blocks.iter().zip(&stored).map(|(c, s)| BLOCK_HEADER + c.name.len() + s.1.len()).sum::<usize>());
    let base_crc = crc(&[out]);
    let start = out.len();
    out.extend_from_slice(TRAILER_MAGIC);
    out.extend_from_slice(&TRAILER_VERSION.to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    out.extend_from_slice(&(start as u64).to_le_bytes());
    out.extend_from_slice(&base_crc.to_le_bytes());
    let sum = crc(&[&out[start..]]);
    out.extend_from_slice(&sum.to_le_bytes());
    for (block, (method, data)) in blocks.iter().zip(&stored) {
        let start = out.len();
        out.extend_from_slice(BLOCK_MAGIC);
        out.extend_from_slice(&(block.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&(block.data.len() as u64).to_le_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(&crc(&[data]).to_le_bytes());
        let sum = crc(&[&out[start..], block.name.as_bytes()]);
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(block.name.as_bytes());
        out.extend_from_slice(data);
    }
    let start = out.len();
    out.extend_from_slice(END_MAGIC);
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    let sum = crc(&[&out[start..]]);
    out.extend_from_slice(&sum.to_le_bytes());
}

struct Block<'a> {
    name: String,
    method: u16,
    content_len: u64,
    data: &'a [u8],
    crc: u32,
}

enum Item<'a> {
    Block(Block<'a>, usize),
    /// The header is valid, but the file ends inside the data.
    CutOff(String),
    End,
    Damaged,
}

fn read_item(data: &[u8], at: usize) -> Item<'_> {
    let mut r = Reader { data, at };
    let parsed = (|| {
        let magic = r.array::<4>()?;
        if &magic == END_MAGIC {
            let (_, sum) = (r.u32()?, r.u32()?);
            return (crc(&[&data[at..at + 8]]) == sum).then_some(Item::End);
        }
        let (name_len, method) = (r.u16()? as usize, r.u16()?);
        let (content_len, stored_len, data_crc, head_crc) = (r.u64()?, r.u64()?, r.u32()?, r.u32()?);
        if &magic != BLOCK_MAGIC || name_len > MAX_NAME {
            return None;
        }
        let name = r.bytes(name_len)?;
        if crc(&[&data[at..at + BLOCK_HEADER - 4], name]) != head_crc {
            return None;
        }
        let name = String::from_utf8(name.to_vec()).ok()?;
        match usize::try_from(stored_len).ok().and_then(|n| r.bytes(n)) {
            Some(data) => Some(Item::Block(Block { name, method, content_len, data, crc: data_crc }, r.at)),
            None => Some(Item::CutOff(name)),
        }
    })();
    parsed.unwrap_or(Item::Damaged)
}

fn unpack(b: &Block) -> Result<Vec<u8>, &'static str> {
    if crc(&[b.data]) != b.crc {
        return Err("the checksum is wrong");
    }
    if b.method == STORED {
        return if b.data.len() as u64 == b.content_len { Ok(b.data.to_vec()) } else { Err("the length is wrong") };
    }
    if b.method != ZLIB {
        return Err("the compression method is unknown");
    }
    if b.content_len > b.data.len() as u64 * MAX_RATIO + 1024 {
        return Err("the length is not possible");
    }
    // The buffer grows with the real data, so a wrong length does not reserve memory.
    let mut out = Vec::with_capacity((b.content_len as usize).min(b.data.len().saturating_mul(4)));
    match ZlibDecoder::new(b.data).take(b.content_len + 1).read_to_end(&mut out) {
        Ok(n) if n as u64 == b.content_len => Ok(out),
        _ => Err("the compressed data is not valid"),
    }
}

fn find(data: &[u8], start: usize, pattern: &[u8]) -> Option<usize> {
    data.get(start..)?.windows(pattern.len()).position(|w| w == pattern).map(|i| i + start)
}

/// Reads the blocks after the base data. The function never fails: each problem adds a text to
/// `warnings`, and the reader continues with the next block.
pub fn read_trailer(data: &[u8], base_len: usize, warnings: &mut Vec<String>) -> Vec<Chunk> {
    if data.len() <= base_len {
        return Vec::new();
    }
    let Some(start) = find(data, base_len, &TRAILER_MAGIC[..]) else {
        warnings.push(format!("{} bytes after the layers have an unknown format. Some document data can be missing.", data.len() - base_len));
        return Vec::new();
    };
    let mut r = Reader { data, at: start + 8 };
    let header = (r.u32(), r.u32(), r.u64(), r.u32(), r.u32());
    let (Some(version), Some(count), Some(_), Some(base_crc), Some(head_crc)) = header else {
        warnings.push("The file is cut off after the layers. Only the layers were read.".into());
        return Vec::new();
    };
    let header_ok = crc(&[&data[start..start + TRAILER_HEADER - 4]]) == head_crc;
    if !header_ok {
        warnings.push("The header after the layers is damaged.".into());
    } else {
        if version > TRAILER_VERSION {
            warnings.push(format!("A newer version of the program (format {version}) saved this file. Some data can be missing."));
        }
        if crc(&[&data[..base_len]]) != base_crc {
            warnings.push("The layers changed after the file was saved. The file can be damaged.".into());
        }
    }

    let mut blocks = Vec::new();
    let mut at = start + TRAILER_HEADER;
    let (mut damaged, mut ended, mut cut_off) = (0, false, false);
    while at < data.len() {
        match read_item(data, at) {
            Item::Block(b, next) => {
                blocks.push(b);
                at = next;
            }
            Item::CutOff(name) => {
                warnings.push(format!("The file is cut off in the block \"{name}\"."));
                cut_off = true;
                break;
            }
            Item::End => {
                ended = true;
                break;
            }
            Item::Damaged => {
                damaged += 1;
                if damaged > MAX_DAMAGED_HEADERS {
                    break;
                }
                // The next valid header can follow at any position.
                let next = [&BLOCK_MAGIC[..], &END_MAGIC[..]].iter().filter_map(|m| find(data, at + 1, m)).min();
                match next {
                    Some(i) => at = i,
                    None => break,
                }
            }
        }
    }
    if !ended && !cut_off {
        warnings.push("The file is cut off. Data at the end is missing.".into());
    } else if damaged > 0 || (header_ok && ended && blocks.len() != count as usize) {
        warnings.push("The header of a data block is damaged. The block was not read.".into());
    }

    let mut total = 0u64;
    let contents: Vec<Result<Vec<u8>, &str>> = blocks
        .iter()
        .map(|b| {
            total = total.saturating_add(b.content_len);
            total <= MAX_CONTENT
        })
        .collect::<Vec<bool>>()
        .into_par_iter()
        .zip(&blocks)
        .map(|(fits, b)| if fits { unpack(b) } else { Err("the content is too large") })
        .collect();
    let mut names = HashSet::new();
    let mut out = Vec::with_capacity(blocks.len());
    for (block, content) in blocks.into_iter().zip(contents) {
        match content {
            Ok(data) if names.insert(block.name.clone()) => out.push(Chunk { name: block.name, data }),
            Ok(_) => warnings.push(format!("The block \"{}\" exists two times. The second one was not read.", block.name)),
            Err(e) => warnings.push(format!("The block \"{}\" is damaged ({e}) and was not read.", block.name)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::format::{decode_rcraft, encode_rcraft};
    use crate::session::StudioSession;

    fn sample() -> Document {
        let mut doc = Document::new(5, 3, Rgba8::new(1, 2, 3, 4));
        doc.ppi = 300;
        let mut l = Layer::new_raster(0, "Ebene ü 日本".as_bytes(), 2, 2, Rgba8::new(9, 8, 7, 6));
        (l.kind, l.blend, l.opacity, l.fill_opacity) = (LayerKind::SmartObject, BlendMode::Multiply, 77, 88);
        (l.offset_x, l.offset_y, l.has_mask, l.mask) = (-3, 40, true, Mask8::new(4, 2, 99));
        (l.flags.visible, l.flags.clipped) = (false, true);
        doc.add_layer(l);
        let mut group = Layer::new_raster(0, b"", 1, 1, Rgba8::transparent());
        (group.kind, group.has_pixels) = (LayerKind::Group, false);
        doc.add_layer(group);
        doc
    }

    #[test]
    fn the_base_data_is_identical_to_the_old_writer_and_reader() {
        for doc in [sample(), StudioSession::new_showcase_doc().doc] {
            let bytes = write_base(&doc);
            assert_eq!(bytes, encode_rcraft(&doc));
            let (mine, used) = read_base(&bytes).unwrap();
            assert_eq!(used, bytes.len());
            let old = decode_rcraft(&bytes).unwrap();
            assert_eq!(format!("{mine:?}"), format!("{old:?}"));
        }
    }

    #[test]
    fn a_wrong_buffer_length_is_repaired_when_writing() {
        let mut doc = sample();
        doc.layers[0].pixels.data.truncate(7);
        (doc.layers[1].mask.w, doc.layers[1].mask.h) = (0, 0);
        let old = decode_rcraft(&write_base(&doc)).expect("an old reader opens the file");
        assert_eq!(old.layers[0].pixels.data[..7], doc.layers[0].pixels.data[..]);
        assert_eq!(old.layers[0].pixels.data[7..], [0; 53]);
        assert_eq!((old.layers[1].mask.w, old.layers[1].mask.h), (1, 1));
    }

    #[test]
    fn invalid_base_data_gives_an_error_without_large_allocations() {
        let good = write_base(&sample());
        for len in 0..good.len() {
            assert!(read_base(&good[..len]).is_err(), "length {len}");
        }
        let with = |at: usize, v: u32| {
            let mut b = good.clone();
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            read_base(&b)
        };
        assert!(with(4, 2).unwrap_err().contains("version 2"));
        assert!(with(8, 0).is_err() && with(12, 16385).is_err());
        assert!(with(20, 1025).is_err() && with(20, 4).is_err());
        // The name follows the id, 8 bytes of settings, x and y.
        let name = BASE_HEADER + 20;
        assert_eq!(good[name..name + 4], 10u32.to_le_bytes(), "the length of \"Background\"");
        assert!(with(name, u32::MAX).unwrap_err().contains("cut off"), "name length");
        assert!(with(name, good.len() as u32).unwrap_err().contains("cut off"), "name length");
        let plane = name + 4 + "Background".len();
        assert!(with(plane, 16384).unwrap_err().contains("length of the image data"));
        assert!(with(plane, 0).is_err() && with(plane + 8, u32::MAX).is_err());
        // A correct description of 1 GB of pixels, with a few bytes of data.
        let mut huge = good.clone();
        for (i, v) in [16384u32, 16384, 1 << 30].into_iter().enumerate() {
            huge[plane + 4 * i..plane + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        assert!(read_document(&huge).unwrap_err().contains("cut off"));
    }

    #[test]
    fn layer_ids_become_unique() {
        let mut doc = sample();
        for (l, id) in doc.layers.iter_mut().zip([7, 7, u32::MAX]) {
            l.id = id;
        }
        let (doc, _) = read_base(&write_base(&doc)).unwrap();
        assert_eq!(doc.layers.iter().map(|l| l.id).collect::<Vec<_>>(), [7, 8, 9]);
        assert_eq!(doc.next_layer_id, 10);
    }

    fn blocks() -> Vec<Chunk> {
        let noise: Vec<u8> = (0..600u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        vec![
            Chunk::new("empty", vec![]),
            Chunk::new("text", b"hello hello hello hello hello hello".to_vec()),
            Chunk::new("v5/ünï/noise", noise),
            Chunk::new("zeros", vec![0; 100_000]),
        ]
    }

    fn file() -> (Vec<u8>, usize) {
        let mut out = write_base(&sample());
        let base = out.len();
        write_trailer(&mut out, &blocks());
        (out, base)
    }

    #[test]
    fn all_blocks_survive_and_an_old_reader_opens_the_file() {
        let (file, base) = file();
        let mut warnings = Vec::new();
        assert_eq!(read_trailer(&file, base, &mut warnings), blocks());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(file.len() < base + 2000, "the zeros are compressed");
        assert_eq!(read_base(&file).unwrap().1, base);
        assert_eq!(decode_rcraft(&file).unwrap().layers.len(), 3);
        assert!(read_trailer(&file[..base], base, &mut warnings).is_empty() && warnings.is_empty(), "a file without a trailer");
    }

    #[test]
    fn a_cut_file_gives_a_warning_and_all_complete_blocks() {
        let (file, base) = file();
        let all = blocks();
        for len in base + 1..file.len() {
            let mut warnings = Vec::new();
            let got = read_trailer(&file[..len], base, &mut warnings);
            assert!(!warnings.is_empty(), "length {len}");
            assert!(got.len() <= all.len() && got == all[..got.len()], "length {len}");
        }
    }

    #[test]
    fn a_changed_byte_gives_a_warning_and_never_wrong_data() {
        let (file, base) = file();
        let all = blocks();
        for at in 0..file.len() {
            for flip in [1u8, 0x80, 0xff] {
                let mut bad = file.clone();
                bad[at] ^= flip;
                let mut warnings = Vec::new();
                let got = read_trailer(&bad, base, &mut warnings);
                assert!(!warnings.is_empty(), "byte {at}");
                assert!(got.iter().all(|c| all.contains(c)), "byte {at}");
                // One changed byte destroys one block at most, except in the magic of the trailer.
                if !(base..base + 8).contains(&at) {
                    assert!(got.len() + 1 >= all.len(), "byte {at}: {} blocks", got.len());
                }
            }
        }
    }

    #[test]
    fn a_false_length_does_not_reserve_memory() {
        let make = |content_len: u64, method: u16, data: &[u8]| {
            let b = Block { name: "x".into(), method, content_len, data, crc: crc(&[data]) };
            unpack(&b)
        };
        let (_, z) = compress(&[0; 5000]);
        assert_eq!(make(5000, ZLIB, &z).unwrap().len(), 5000);
        assert!(make(4999, ZLIB, &z).is_err() && make(5001, ZLIB, &z).is_err());
        assert!(make(u64::MAX, ZLIB, &z).is_err() && make(u64::MAX, STORED, &z).is_err());
        assert!(make(3, 9, b"abc").is_err());
    }
}
