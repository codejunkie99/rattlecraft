//! The parts of a PSD or PSB file.
//!
//! The model keeps each length, pad byte and unknown part. So `File::parse(x)?.write()? == x`
//! is true for every input that `parse` accepts, also for a damaged file. Parts share the
//! buffer of the input, and a changed part has its own buffer.

use super::bytes::{Blob, Put, Reader};
use super::codec;
use super::mask::MaskInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    Psd,
    Psb,
}

impl Version {
    /// PSB files have 8-byte lengths for large parts.
    pub fn wide(self) -> bool {
        self == Self::Psb
    }

    /// The largest width and height.
    pub fn max_side(self) -> u32 {
        if self.wide() { 300_000 } else { 30_000 }
    }

    pub fn name(self) -> &'static str {
        if self.wide() { "psb" } else { "psd" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    Cmyk,
    Multichannel,
    Duotone,
    Lab,
}

impl Mode {
    pub fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => Self::Bitmap,
            1 => Self::Gray,
            2 => Self::Indexed,
            3 => Self::Rgb,
            4 => Self::Cmyk,
            7 => Self::Multichannel,
            8 => Self::Duotone,
            9 => Self::Lab,
            _ => return None,
        })
    }

    pub fn code(self) -> u16 {
        match self {
            Self::Bitmap => 0,
            Self::Gray => 1,
            Self::Indexed => 2,
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Multichannel => 7,
            Self::Duotone => 8,
            Self::Lab => 9,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bitmap => "bitmap",
            Self::Gray => "gray",
            Self::Indexed => "indexed",
            Self::Rgb => "rgb",
            Self::Cmyk => "cmyk",
            Self::Multichannel => "multichannel",
            Self::Duotone => "duotone",
            Self::Lab => "lab",
        }
    }

    /// The number of color channels. A multichannel file has only spot channels, and the header
    /// gives their count.
    pub fn colors(self, channels: u16) -> usize {
        match self {
            Self::Bitmap | Self::Gray | Self::Indexed | Self::Duotone => 1,
            Self::Rgb | Self::Lab => 3,
            Self::Cmyk => 4,
            Self::Multichannel => channels as usize,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: Version,
    pub reserved: [u8; 6],
    pub channels: u16,
    pub height: u32,
    pub width: u32,
    pub depth: u16,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub top: i32,
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, w: i32, h: i32) -> Self {
        Self { top, left, bottom: top.saturating_add(h), right: left.saturating_add(w) }
    }

    pub fn width(&self) -> usize {
        (self.right as i64 - self.left as i64).max(0) as usize
    }

    pub fn height(&self) -> usize {
        (self.bottom as i64 - self.top as i64).max(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    pub fn read(r: &mut Reader) -> Result<Self, String> {
        Ok(Self { top: r.i32()?, left: r.i32()?, bottom: r.i32()?, right: r.i32()? })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        for v in [self.top, self.left, self.bottom, self.right] {
            Put::i32(out, v);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageResource {
    pub signature: [u8; 4],
    pub id: u16,
    /// The Pascal string with its pad byte.
    pub name: Blob,
    pub data: Blob,
    pub pad: Blob,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resources {
    pub items: Vec<ImageResource>,
    /// Bytes that are not a valid resource.
    pub tail: Blob,
}

/// A block with a 4-character key: additional information for a layer or for the document.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub signature: [u8; 4],
    pub key: [u8; 4],
    /// The length has 8 bytes.
    pub wide: bool,
    pub data: BlockData,
    /// Bytes after the data that the length does not include.
    pub pad: Blob,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockData {
    Raw(Blob),
    /// The layers of a document with 16 or 32 bits (`Lr16`, `Lr32`).
    Layers(LayerInfo),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// 0 and more: a color channel. -1: transparency. -2: user mask. -3: real user mask.
    pub id: i16,
    /// The compression code and the data.
    pub data: Blob,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerRecord {
    pub rect: Rect,
    pub channels: Vec<Channel>,
    pub signature: [u8; 4],
    pub blend: [u8; 4],
    pub opacity: u8,
    pub clipping: u8,
    pub flags: u8,
    pub filler: u8,
    /// `None` when the record ends before this part.
    pub mask: Option<Blob>,
    pub ranges: Option<Blob>,
    /// The Pascal string with its pad bytes.
    pub name: Option<Blob>,
    pub blocks: Vec<Block>,
    pub tail: Blob,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerInfo {
    /// The part has a layer count. An empty part has no count.
    pub present: bool,
    /// The count is negative in the file: the first extra channel of the merged image is the
    /// transparency of the document.
    pub merged_alpha: bool,
    /// Index 0 is the bottom layer.
    pub layers: Vec<LayerRecord>,
    pub tail: Blob,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerSection {
    pub main: Option<LayerInfo>,
    /// Bytes between the layers and the global mask that the length does not include.
    pub main_pad: Blob,
    pub global_mask: Option<Blob>,
    pub blocks: Vec<Block>,
    pub tail: Blob,
    /// Why the layers cannot be read. Then `tail` or a raw block has their bytes.
    pub damage: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub header: Header,
    pub color_data: Blob,
    pub resources: Resources,
    pub layers: LayerSection,
    /// The compression code and the data of the merged image, and all bytes after it.
    pub image: Blob,
}

pub const SIGNATURE: [u8; 4] = *b"8BIM";
pub const SIGNATURE_WIDE: [u8; 4] = *b"8B64";

/// Keys with an 8-byte length in PSB files. The first line is the list of the specification.
const WIDE_KEYS: &[&[u8; 4]] = &[
    b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2", b"FEid", b"FXid", b"PxSD",
    b"cinf", b"pths", b"extd", b"extn", b"abdd", b"lnkE", b"lnk3", b"lnkD",
];

/// Takes `n` bytes as a blob. `r` reads the bytes of `src`.
fn take(r: &mut Reader, src: &Blob, n: usize) -> Result<Blob, String> {
    let at = r.pos();
    r.skip(n)?;
    Ok(src.slice(at..at + n))
}

fn is_signature(s: &[u8]) -> bool {
    s.starts_with(&SIGNATURE) || s.starts_with(&SIGNATURE_WIDE)
}

impl File {
    pub fn parse(src: &Blob) -> Result<Self, String> {
        let mut r = Reader::new(src);
        if r.take(4)? != b"8BPS" {
            return Err("this is not a Photoshop file".into());
        }
        let version = match r.u16()? {
            1 => Version::Psd,
            2 => Version::Psb,
            v => return Err(format!("version {v} of the Photoshop format is unknown")),
        };
        let header = Header {
            version,
            reserved: r.array()?,
            channels: r.u16()?,
            height: r.u32()?,
            width: r.u32()?,
            depth: r.u16()?,
            mode: {
                let code = r.u16()?;
                Mode::from_code(code).ok_or_else(|| format!("the color mode {code} is unknown"))?
            },
        };
        let (w, h) = (header.width, header.height);
        if w == 0 || h == 0 || w > 300_000 || h > 300_000 {
            return Err(format!("the image size {w} x {h} is not valid"));
        }
        if !matches!(header.depth, 1 | 8 | 16 | 32) {
            return Err(format!("the depth of {} bits is not valid", header.depth));
        }
        if !(1..=56).contains(&header.channels) {
            return Err(format!("the channel count {} is not valid", header.channels));
        }
        let n = r.length(false).map_err(|e| format!("color mode data: {e}"))?;
        let color_data = take(&mut r, src, n)?;
        let n = r.length(false).map_err(|e| format!("image resources: {e}"))?;
        let resources = Resources::parse(&take(&mut r, src, n)?);
        let n = r.length(version.wide()).map_err(|e| format!("layer section: {e}"))?;
        let layers = LayerSection::parse(&take(&mut r, src, n)?, version.wide());
        let image = src.from_offset(r.pos());
        Ok(Self { header, color_data, resources, layers, image })
    }

    pub fn write(&self) -> Result<Vec<u8>, String> {
        let h = &self.header;
        let wide = h.version.wide();
        let mut out = Vec::with_capacity(self.image.len() + 4096);
        out.put(b"8BPS");
        Put::u16(&mut out, if wide { 2 } else { 1 });
        out.put(&h.reserved);
        Put::u16(&mut out, h.channels);
        Put::u32(&mut out, h.height);
        Put::u32(&mut out, h.width);
        Put::u16(&mut out, h.depth);
        Put::u16(&mut out, h.mode.code());
        section(&mut out, false, |out| {
            out.put(&self.color_data);
            Ok(())
        })?;
        section(&mut out, false, |out| self.resources.write(out))?;
        section(&mut out, wide, |out| self.layers.write(out, wide))?;
        out.put(&self.image);
        Ok(out)
    }

    /// The part with the layer records. Documents with 16 and 32 bits have it in a block.
    pub fn layer_info(&self) -> Option<&LayerInfo> {
        let main = self.layers.main.as_ref();
        if let Some(info) = main.filter(|m| !m.layers.is_empty()) {
            return Some(info);
        }
        let block = self.layers.blocks.iter().find_map(|b| match &b.data {
            BlockData::Layers(info) => Some(info),
            BlockData::Raw(_) => None,
        });
        block.or(main)
    }

    pub fn layer_info_mut(&mut self) -> Option<&mut LayerInfo> {
        let main = self.layers.main.as_mut();
        if main.as_ref().is_some_and(|m| !m.layers.is_empty()) {
            return main;
        }
        let block = self.layers.blocks.iter_mut().find_map(|b| match &mut b.data {
            BlockData::Layers(info) => Some(info),
            BlockData::Raw(_) => None,
        });
        block.or(main)
    }

    pub fn records(&self) -> &[LayerRecord] {
        self.layer_info().map_or(&[], |i| &i.layers)
    }

    /// Changes the file between PSD and PSB. Image data does not change, only the lengths.
    pub fn convert(&mut self, to: Version) -> Result<(), String> {
        let from = self.header.version;
        if from == to {
            return Ok(());
        }
        let (w, h) = (self.header.width, self.header.height);
        if w.max(h) > to.max_side() {
            return Err(format!("a PSD file has at most 30,000 pixels on a side, and the image has {w} x {h}. Use PSB."));
        }
        let depth = self.header.depth;
        if let Some(info) = self.layer_info_mut() {
            for (i, layer) in info.layers.iter_mut().enumerate() {
                let mask = layer.mask.as_ref().map(|m| MaskInfo::parse(m)).unwrap_or_default();
                for ch in &mut layer.channels {
                    let rect = match ch.id {
                        -2 => mask.rect,
                        -3 => mask.real.as_ref().map_or(mask.rect, |r| r.rect),
                        _ => layer.rect,
                    };
                    ch.data = convert_plane(&ch.data, rect.width(), rect.height(), depth, from, to)
                        .map_err(|e| format!("layer {}, channel {}: {e}", i + 1, ch.id))?;
                }
                convert_blocks(&mut layer.blocks, to);
            }
        }
        convert_blocks(&mut self.layers.blocks, to);
        let rows = h as usize * self.header.channels as usize;
        self.image = convert_plane(&self.image, w as usize, rows, depth, from, to).map_err(|e| format!("merged image: {e}"))?;
        self.header.version = to;
        Ok(())
    }
}

fn convert_plane(data: &Blob, w: usize, rows: usize, depth: u16, from: Version, to: Version) -> Result<Blob, String> {
    if data.get(..2) != Some(&[0, 1]) || w == 0 || rows == 0 {
        return Ok(data.clone());
    }
    match codec::convert_rle_table(data, rows, from.wide(), to.wide()) {
        Ok(v) => Ok(v.into()),
        Err(_) => {
            let plane = codec::decode_with_code(data, w, rows, depth, from.wide())?;
            Ok(codec::encode_with_code(codec::Compression::Zip, &plane, w, rows, depth, to.wide()).into())
        }
    }
}

fn convert_blocks(blocks: &mut [Block], to: Version) {
    for b in blocks {
        b.wide = to.wide() && WIDE_KEYS.contains(&&b.key);
        b.signature = if b.wide { SIGNATURE_WIDE } else { SIGNATURE };
    }
}

/// Writes a length and the bytes that `f` adds.
fn section(out: &mut Vec<u8>, wide: bool, f: impl FnOnce(&mut Vec<u8>) -> Result<(), String>) -> Result<(), String> {
    let at = out.len();
    out.length(0, wide);
    let start = out.len();
    f(out)?;
    let n = out.len() - start;
    if wide {
        out[at..start].copy_from_slice(&(n as u64).to_be_bytes());
    } else {
        let n = u32::try_from(n).map_err(|_| "a part is larger than 4 GB. Use the PSB format.")?;
        out[at..start].copy_from_slice(&n.to_be_bytes());
    }
    Ok(())
}

fn put_length(out: &mut Vec<u8>, n: usize, wide: bool) -> Result<(), String> {
    if !wide && u32::try_from(n).is_err() {
        return Err("a part is larger than 4 GB. Use the PSB format.".into());
    }
    out.length(n, wide);
    Ok(())
}

impl Resources {
    pub fn parse(src: &Blob) -> Self {
        let mut items = Vec::new();
        let mut r = Reader::new(src);
        let mut end = 0;
        while let Ok(item) = ImageResource::read(&mut r, src) {
            items.push(item);
            end = r.pos();
        }
        Self { items, tail: src.from_offset(end) }
    }

    fn write(&self, out: &mut Vec<u8>) -> Result<(), String> {
        for i in &self.items {
            out.put(&i.signature);
            Put::u16(out, i.id);
            out.put(&i.name);
            put_length(out, i.data.len(), false)?;
            out.put(&i.data);
            out.put(&i.pad);
        }
        out.put(&self.tail);
        Ok(())
    }

    pub fn get(&self, id: u16) -> Option<&Blob> {
        self.items.iter().find(|i| i.id == id && i.signature == SIGNATURE).map(|i| &i.data)
    }

    /// Replaces or adds a resource. Equal data changes nothing.
    pub fn set(&mut self, id: u16, data: Vec<u8>) {
        self.set_named(id, None, data);
    }

    /// `name`: the new name of the resource, for example of a path. `None` keeps the name.
    pub fn set_named(&mut self, id: u16, name: Option<&str>, data: Vec<u8>) {
        let raw_name = |s: &str| {
            let mut v = Vec::new();
            v.pascal(&super::bytes::to_code_page(s), 2);
            Blob::new(v)
        };
        let pad = Blob::new(vec![0; data.len() % 2]);
        match self.items.iter_mut().find(|i| i.id == id && i.signature == SIGNATURE) {
            Some(i) => {
                if let Some(n) = name
                    && i.name() != n
                {
                    i.name = raw_name(n);
                }
                if i.data[..] != data[..] {
                    (i.data, i.pad) = (data.into(), pad);
                }
            }
            None => {
                let item =
                    ImageResource { signature: SIGNATURE, id, name: raw_name(name.unwrap_or("")), data: data.into(), pad };
                // The resources of Photoshop are not in a strict order, but the paths follow
                // each other and "print flags" is last.
                let at = self.items.iter().rposition(|i| i.id <= id && i.id < 10000).map_or(0, |p| p + 1);
                self.items.insert(at, item);
            }
        }
    }

    pub fn remove(&mut self, id: u16) {
        self.items.retain(|i| i.id != id || i.signature != SIGNATURE);
    }
}

impl ImageResource {
    fn read(r: &mut Reader, src: &Blob) -> Result<Self, String> {
        let signature: [u8; 4] = r.array()?;
        // Other programs use their own signatures, for example `MeSa`, `AgHg` and `PHUT`.
        if !signature.iter().all(|b| b.is_ascii_alphanumeric()) {
            return Err("the signature of a resource is damaged".into());
        }
        let id = r.u16()?;
        let start = r.pos();
        r.pascal(2)?;
        let name = src.slice(start..r.pos());
        let n = r.length(false)?;
        let data = take(r, src, n)?;
        let pad = take(r, src, (n % 2).min(r.remaining()))?;
        Ok(Self { signature, id, name, data, pad })
    }

    pub fn name(&self) -> String {
        let n = self.name.first().map_or(0, |&n| n as usize);
        super::bytes::from_code_page(self.name.get(1..1 + n).unwrap_or(&[]))
    }
}

impl LayerSection {
    pub fn parse(src: &Blob, wide: bool) -> Self {
        let mut out = Self::default();
        let mut r = Reader::new(src);
        if r.at_end() {
            return out;
        }
        match r.length(wide).and_then(|n| take(&mut r, src, n)).and_then(|part| LayerInfo::parse(&part, wide)) {
            Ok(info) => out.main = Some(info),
            Err(e) => {
                out.damage = Some(e);
                out.tail = src.clone();
                return out;
            }
        }
        // Some writers do not count the pad byte in the length.
        let odd = r.pos() % 2;
        let start = r.pos();
        if let Some(pad) = [0, odd].into_iter().find(|&p| global_mask_at(src, start + p).is_some()) {
            out.main_pad = src.slice(start..start + pad);
            let (mask, end) = global_mask_at(src, start + pad).unwrap_or_default();
            out.global_mask = Some(src.slice(mask..end));
            (out.blocks, out.tail) = parse_blocks(&src.from_offset(end), wide);
            for b in &mut out.blocks {
                if matches!(&b.key, b"Lr16" | b"Lr32" | b"Layr")
                    && let BlockData::Raw(data) = &b.data
                {
                    match LayerInfo::parse(data, wide) {
                        Ok(info) => b.data = BlockData::Layers(info),
                        Err(e) => out.damage = Some(e),
                    }
                }
            }
        } else {
            out.tail = src.from_offset(start);
        }
        out
    }

    fn write(&self, out: &mut Vec<u8>, wide: bool) -> Result<(), String> {
        if let Some(main) = &self.main {
            section(out, wide, |out| main.write(out, wide))?;
        }
        out.put(&self.main_pad);
        if let Some(mask) = &self.global_mask {
            put_length(out, mask.len(), false)?;
            out.put(mask);
        }
        for b in &self.blocks {
            b.write(out, wide)?;
        }
        out.put(&self.tail);
        Ok(())
    }
}

/// The range of the global mask data when `at` is the position of its length.
fn global_mask_at(src: &Blob, at: usize) -> Option<(usize, usize)> {
    let n = src.get(at..at + 4)?;
    let n = u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize;
    let end = (at + 4).checked_add(n).filter(|&e| e <= src.len())?;
    let rest = &src[end..];
    (rest.len() < 12 || is_signature(rest) || rest.iter().take(4).all(|&b| b == 0)).then_some((at + 4, end))
}

impl LayerInfo {
    pub fn parse(src: &Blob, wide: bool) -> Result<Self, String> {
        if src.is_empty() {
            return Ok(Self::default());
        }
        let mut r = Reader::new(src);
        let count = r.i16()?;
        let n = r.count(count.unsigned_abs() as usize, 34)?;
        let mut layers = Vec::with_capacity(n);
        let mut sizes = Vec::new();
        for i in 0..n {
            layers.push(LayerRecord::read(&mut r, src, wide, &mut sizes).map_err(|e| format!("layer record {}: {e}", i + 1))?);
        }
        let mut sizes = sizes.into_iter();
        for (i, layer) in layers.iter_mut().enumerate() {
            for ch in &mut layer.channels {
                let n = sizes.next().unwrap_or(0);
                let n = usize::try_from(n).map_err(|_| "a channel is too large")?;
                ch.data = take(&mut r, src, n).map_err(|e| format!("layer {}, channel {}: {e}", i + 1, ch.id))?;
            }
        }
        Ok(Self { present: true, merged_alpha: count < 0, layers, tail: src.from_offset(r.pos()) })
    }

    pub fn write(&self, out: &mut Vec<u8>, wide: bool) -> Result<(), String> {
        if self.present {
            // A negative count goes to -32768, a positive count to 32767.
            let n = self.layers.len();
            if n > 32767 + self.merged_alpha as usize {
                return Err(format!("the file has {n} layers, and the format permits 32767"));
            }
            Put::i16(out, if self.merged_alpha { (-(n as i32)) as i16 } else { n as i16 });
            for l in &self.layers {
                l.write(out, wide)?;
            }
            for ch in self.layers.iter().flat_map(|l| &l.channels) {
                out.put(&ch.data);
            }
        }
        out.put(&self.tail);
        Ok(())
    }
}

impl LayerRecord {
    fn read(r: &mut Reader, src: &Blob, wide: bool, sizes: &mut Vec<u64>) -> Result<Self, String> {
        let rect = Rect::read(r)?;
        let n = r.u16()? as usize;
        let n = r.count(n, if wide { 10 } else { 6 })?;
        let mut channels = Vec::with_capacity(n);
        for _ in 0..n {
            channels.push(Channel { id: r.i16()?, data: Blob::default() });
            sizes.push(if wide { r.u64()? } else { r.u32()? as u64 });
        }
        let signature = r.array()?;
        if !is_signature(&signature) {
            return Err(format!("the signature is not correct at offset {}", r.pos() - 4));
        }
        let mut layer = Self {
            rect,
            channels,
            signature,
            blend: r.array()?,
            opacity: r.u8()?,
            clipping: r.u8()?,
            flags: r.u8()?,
            filler: r.u8()?,
            mask: None,
            ranges: None,
            name: None,
            blocks: Vec::new(),
            tail: Blob::default(),
        };
        let n = r.length(false)?;
        let extra = take(r, src, n)?;
        let mut e = Reader::new(&extra);
        let mut end = 0;
        // Each part is optional. The bytes of a damaged part stay in `tail`.
        let mut part = |e: &mut Reader| -> Option<Blob> {
            let n = e.length(false).ok()?;
            let b = take(e, &extra, n).ok()?;
            end = e.pos();
            Some(b)
        };
        layer.mask = part(&mut e);
        if layer.mask.is_some() {
            layer.ranges = part(&mut e);
        }
        if layer.ranges.is_some() && e.pascal(4).is_ok() {
            layer.name = Some(extra.slice(end..e.pos()));
            end = e.pos();
            (layer.blocks, layer.tail) = parse_blocks(&extra.from_offset(end), wide);
        } else {
            layer.tail = extra.from_offset(end);
        }
        Ok(layer)
    }

    fn write(&self, out: &mut Vec<u8>, wide: bool) -> Result<(), String> {
        self.rect.write(out);
        Put::u16(out, u16::try_from(self.channels.len()).map_err(|_| "a layer has too many channels")?);
        for ch in &self.channels {
            Put::i16(out, ch.id);
            put_length(out, ch.data.len(), wide)?;
        }
        out.put(&self.signature);
        out.put(&self.blend);
        out.put(&[self.opacity, self.clipping, self.flags, self.filler]);
        section(out, false, |out| {
            for part in [&self.mask, &self.ranges].into_iter().flatten() {
                put_length(out, part.len(), false)?;
                out.put(part);
            }
            if let Some(name) = &self.name {
                out.put(name);
            }
            for b in &self.blocks {
                b.write(out, wide)?;
            }
            out.put(&self.tail);
            Ok(())
        })
    }

    pub fn channel(&self, id: i16) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// The name of the Pascal string.
    pub fn short_name(&self) -> &[u8] {
        let raw = self.name.as_deref().unwrap_or(&[]);
        let n = raw.first().map_or(0, |&n| n as usize);
        raw.get(1..1 + n).unwrap_or(&[])
    }
}

/// Reads blocks to the end or to the first bytes that are not a block. These bytes are the
/// second result.
pub fn parse_blocks(src: &Blob, wide: bool) -> (Vec<Block>, Blob) {
    let mut blocks = Vec::new();
    let mut at = 0;
    while let Some((block, end)) = parse_block(src, at, wide) {
        blocks.push(block);
        at = end;
    }
    (blocks, src.from_offset(at))
}

/// The specification says that lengths are even, that some keys have an 8-byte length in PSB
/// files, and nothing about other keys. Files of Photoshop also have lengths without the pad
/// bytes and more keys with 8 bytes. So the reader takes the first length that leads to the
/// next block or to the end of the section.
fn parse_block(src: &Blob, at: usize, wide_file: bool) -> Option<(Block, usize)> {
    let head = src.get(at..at + 8)?;
    if !is_signature(head) {
        return None;
    }
    let signature = [head[0], head[1], head[2], head[3]];
    let key = [head[4], head[5], head[6], head[7]];
    let widths: &[bool] = if signature == SIGNATURE_WIDE {
        &[true]
    } else if !wide_file {
        &[false]
    } else if WIDE_KEYS.contains(&&key) {
        &[true, false]
    } else {
        &[false, true]
    };
    let mut first = None;
    for &wide in widths {
        let mut r = Reader::new(&src[at + 8..]);
        let Ok(n) = r.length(wide) else { continue };
        let start = at + 8 + r.pos();
        if let Some(pad) = pad_after(src, start + n) {
            first = Some((wide, start, start + n, pad));
            break;
        }
        first = first.or(Some((wide, start, start + n, 0)));
    }
    let (wide, start, end, pad) = first?;
    let data = BlockData::Raw(src.slice(start..end));
    Some((Block { signature, key, wide, data, pad: src.slice(end..end + pad) }, end + pad))
}

/// The number of pad bytes between `end` and the next block or the end of the section.
fn pad_after(src: &Blob, end: usize) -> Option<usize> {
    let rest = &src[end..];
    if let Some(p) = (0..4).find(|&p| p == rest.len() || rest.get(p..).is_some_and(is_signature)) {
        return Some(p);
    }
    let zeros = rest.iter().take_while(|&&b| b == 0).count();
    (zeros == rest.len() || is_signature(&rest[zeros..])).then_some(zeros)
}

impl Block {
    /// A new block. `wide` is true for PSB files.
    pub fn new(key: &[u8; 4], data: Vec<u8>, wide: bool) -> Self {
        let wide = wide && WIDE_KEYS.contains(&key);
        let mut b = Self {
            signature: if wide { SIGNATURE_WIDE } else { SIGNATURE },
            key: *key,
            wide,
            data: BlockData::Raw(Blob::default()),
            pad: Blob::default(),
        };
        b.set(data);
        b
    }

    /// Replaces the data. Photoshop counts the pad bytes in the length of most blocks, but not
    /// for these keys, where the data has no length of its own.
    fn set(&mut self, mut data: Vec<u8>) {
        let pad = data.len().next_multiple_of(4) - data.len();
        self.pad = Blob::default();
        if matches!(&self.key, b"Txt2" | b"cinf" | b"extn") {
            self.pad = Blob::new(vec![0; pad]);
        } else {
            data.resize(data.len() + pad, 0);
        }
        self.data = BlockData::Raw(data.into());
    }

    fn write(&self, out: &mut Vec<u8>, wide_file: bool) -> Result<(), String> {
        out.put(&self.signature);
        out.put(&self.key);
        match &self.data {
            BlockData::Raw(d) => {
                put_length(out, d.len(), self.wide)?;
                out.put(d);
            }
            BlockData::Layers(info) => section(out, self.wide, |out| info.write(out, wide_file))?,
        }
        out.put(&self.pad);
        Ok(())
    }

    pub fn raw(&self) -> Option<&Blob> {
        match &self.data {
            BlockData::Raw(b) => Some(b),
            BlockData::Layers(_) => None,
        }
    }
}

/// Access to a list of blocks by key.
pub trait Blocks {
    fn block(&self, key: &[u8; 4]) -> Option<&Blob>;
    /// Replaces the first block with this key, or adds a block at the end. Data that is equal,
    /// or equal without pad bytes, changes nothing.
    fn set_block(&mut self, key: &[u8; 4], data: Vec<u8>, wide_file: bool);
    fn remove_block(&mut self, key: &[u8; 4]);
}

impl Blocks for Vec<Block> {
    fn block(&self, key: &[u8; 4]) -> Option<&Blob> {
        self.iter().filter(|b| &b.key == key).find_map(Block::raw)
    }

    fn set_block(&mut self, key: &[u8; 4], data: Vec<u8>, wide_file: bool) {
        match self.iter_mut().find(|b| &b.key == key) {
            Some(b) => {
                let same = b.raw().is_some_and(|old| {
                    old.len() >= data.len()
                        && old.len() < data.len() + 4
                        && old[..data.len()] == data[..]
                        && old[data.len()..].iter().all(|&b| b == 0)
                });
                if !same {
                    b.set(data);
                }
            }
            None => self.push(Block::new(key, data, wide_file)),
        }
    }

    fn remove_block(&mut self, key: &[u8; 4]) {
        self.retain(|b| &b.key != key);
    }
}
