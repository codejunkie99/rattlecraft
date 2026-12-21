//! ICC profiles inside PNG, JPEG, TIFF, WebP and PSD files.
//!
//! The functions find the format by the first bytes. They copy the compressed pixels without
//! a change. A damaged file gives no profile, and a file that is not understood stays as it is.

use std::io::{Read, Write};

use super::builtin;
use super::curve::Curve;
use super::icc::{MAX_PROFILE_BYTES, Space};
use super::spaces::xy_to_xyz;
use super::writer::{Version, rgb_profile};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_ICC: &[u8] = b"ICC_PROFILE\0";
/// A segment holds 65535 bytes with its length, the name and two counters.
const JPEG_PART: usize = 65519;
const TIFF_ICC: u16 = 34675;
const PSD_ICC: u16 = 1039;

fn be16(b: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(o..o.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn be32(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn le32(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn part(b: &[u8], o: usize, len: usize) -> Option<&[u8]> {
    b.get(o..o.checked_add(len)?)
}

fn is_tiff(b: &[u8]) -> bool {
    matches!(b.get(..4), Some(b"II\x2a\0" | b"MM\0\x2a" | b"II\x2b\0" | b"MM\0\x2b"))
}

fn is_webp(b: &[u8]) -> bool {
    b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP")
}

/// The ICC profile of a file. PNG can also name a color space without a profile.
pub fn read(b: &[u8]) -> Option<Vec<u8>> {
    let icc = if b.starts_with(PNG) {
        read_png(b)
    } else if b.starts_with(&[0xff, 0xd8]) {
        read_jpeg(b)
    } else if is_tiff(b) {
        Tiff::open(b)?.data(TIFF_ICC)
    } else if is_webp(b) {
        webp_chunks(b).find(|c| c.0 == *b"ICCP").map(|c| c.1.to_vec())
    } else if b.starts_with(b"8BPS") {
        let (start, end) = psd_resources(b)?;
        psd_blocks(b.get(start..end)?).find(|r| r.0 == PSD_ICC).map(|r| r.1.to_vec())
    } else {
        None
    };
    icc.filter(|p| (128..=MAX_PROFILE_BYTES).contains(&p.len()))
}

/// The number of color channels in the file: 1, 3 or 4. An alpha channel does not count.
fn color_channels(b: &[u8]) -> Option<usize> {
    if b.starts_with(PNG) {
        return Some(if matches!(b.get(25)?, 0 | 4) { 1 } else { 3 });
    }
    if b.starts_with(&[0xff, 0xd8]) {
        return jpeg_segments(b)
            .find(|s| matches!(s.0, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf))
            .and_then(|s| s.1.get(5).map(|n| *n as usize));
    }
    if is_tiff(b) {
        // The photometric interpretation: 0 and 1 are gray, 5 is ink, 8 is Lab.
        return match Tiff::open(b)?.number(262)? {
            0 | 1 => Some(1),
            2 | 3 | 6 => Some(3),
            5 => Some(4),
            _ => None,
        };
    }
    if is_webp(b) {
        return Some(3);
    }
    // The color mode of a PSD file: 1 gray, 2 indexed, 3 RGB, 4 CMYK, 8 duotone.
    match be16(b.strip_prefix(b"8BPS")?, 20)? {
        1 | 8 => Some(1),
        2 | 3 => Some(3),
        4 => Some(4),
        _ => None,
    }
}

/// Adds a profile. `choose` gives the ICC bytes for the color space of the file. A file that
/// has a profile already does not change.
pub fn write(b: Vec<u8>, choose: impl FnOnce(Space) -> Option<Vec<u8>>) -> Vec<u8> {
    let space = match color_channels(&b) {
        Some(1) => Space::Gray,
        Some(3) => Space::Rgb,
        Some(4) => Space::Cmyk,
        _ => return b,
    };
    let png = b.starts_with(PNG);
    if !png && read(&b).is_some() {
        return b;
    }
    let Some(icc) = choose(space) else { return b };
    let out = if png {
        write_png(&b, &icc)
    } else if b.starts_with(&[0xff, 0xd8]) {
        write_jpeg(&b, &icc)
    } else if is_tiff(&b) {
        write_tiff(&b, &icc)
    } else if is_webp(&b) {
        write_webp(&b, &icc)
    } else {
        write_psd(&b, &icc)
    };
    out.unwrap_or(b)
}

/// Type and data of each PNG chunk.
fn png_chunks(b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut at = PNG.len();
    std::iter::from_fn(move || {
        let len = be32(b, at)?;
        let kind: [u8; 4] = part(b, at + 4, 4)?.try_into().ok()?;
        let data = part(b, at + 8, len)?;
        at = at + 12 + len;
        Some((kind, data))
    })
}

fn read_png(b: &[u8]) -> Option<Vec<u8>> {
    let mut found = [None; 5];
    for (kind, data) in png_chunks(b).take_while(|c| &c.0 != b"IDAT") {
        let slot = match &kind {
            b"cICP" => 0,
            b"iCCP" => 1,
            b"sRGB" => 2,
            b"gAMA" => 3,
            b"cHRM" => 4,
            _ => continue,
        };
        found[slot] = Some(data);
    }
    // The order of priority in the PNG specification.
    let [cicp, iccp, srgb, gama, chrm] = found;
    let builtin = |i: usize| Some(builtin::get(i).bytes.to_vec());
    if let Some([primaries, transfer, 0, 1]) = cicp {
        match (primaries, transfer) {
            (1, 13) => return builtin(builtin::SRGB),
            (12, 13) => return builtin(builtin::DISPLAY_P3),
            (1, 1 | 6) => return builtin(builtin::REC_709),
            (9, 1 | 6 | 14 | 15) => return builtin(builtin::REC_2020),
            (1, 8) => return builtin(builtin::LINEAR),
            _ => {}
        }
    }
    if let Some(d) = iccp {
        let name = d.iter().take(80).position(|c| *c == 0)?;
        // After the name: the compression method 0, then zlib data.
        let mut out = Vec::new();
        let zlib = flate2::read::ZlibDecoder::new(d.get(name + 2..)?);
        if zlib.take(MAX_PROFILE_BYTES as u64 + 1).read_to_end(&mut out).is_ok() && out.len() >= 128 {
            return Some(out);
        }
    }
    if srgb.is_some() {
        return builtin(builtin::SRGB);
    }
    let gamma = be32(gama?, 0).filter(|g| (1_000..=1_000_000).contains(g))? as f64 / 100_000.0;
    let points = chrm.and_then(|d| (0..8).map(|i| Some(be32(d, 4 * i)? as f64 / 100_000.0)).collect::<Option<Vec<f64>>>());
    let srgb_points = [0.3127, 0.3290, 0.64, 0.33, 0.30, 0.60, 0.15, 0.06];
    let points = points.unwrap_or(srgb_points.to_vec());
    let same = points.iter().zip(srgb_points).all(|(a, b)| (a - b).abs() < 0.0015);
    if same && (gamma - 0.45455).abs() < 0.001 {
        return builtin(builtin::SRGB);
    }
    let xy = |i: usize| [points[i], points[i + 1]];
    if xy(0)[1] <= 0.0 {
        return None;
    }
    let name = format!("PNG gamma {gamma:.5}");
    rgb_profile(Version::V4, &name, [xy(2), xy(4), xy(6)], xy_to_xyz(xy(0)), &Curve::gamma(1.0 / gamma))
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(kind);
    out.extend(data);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    out.extend(crc.sum().to_be_bytes());
}

fn write_png(b: &[u8], icc: &[u8]) -> Option<Vec<u8>> {
    let mut z = flate2::write::ZlibEncoder::new(b"ICC profile\0\0".to_vec(), flate2::Compression::default());
    z.write_all(icc).ok()?;
    let data = z.finish().ok()?;
    let mut out = PNG.to_vec();
    for (kind, chunk) in png_chunks(b) {
        if matches!(&kind, b"iCCP" | b"sRGB" | b"gAMA" | b"cHRM" | b"cICP") {
            continue;
        }
        png_chunk(&mut out, &kind, chunk);
        if &kind == b"IHDR" {
            png_chunk(&mut out, b"iCCP", &data);
        }
    }
    // A file that is cut in the middle has no end chunk. Do not make it shorter.
    out.ends_with(b"IEND\xae\x42\x60\x82").then_some(out)
}

/// Marker, data and start offset of each JPEG segment before the pixels.
fn jpeg_segments(b: &[u8]) -> impl Iterator<Item = (u8, &[u8], usize)> {
    let mut at = 2;
    std::iter::from_fn(move || {
        while b.get(at) == Some(&0xff) && b.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let marker = *b.get(at + 1)?;
        if b[at] != 0xff || matches!(marker, 0 | 0xd8 | 0xd9 | 0xda) {
            return None;
        }
        let start = at;
        if matches!(marker, 1 | 0xd0..=0xd7) {
            at += 2;
            return Some((marker, &[][..], start));
        }
        let len = be16(b, at + 2)?;
        let data = part(b, at + 4, len.checked_sub(2)?)?;
        at += 2 + len;
        Some((marker, data, start))
    })
}

fn read_jpeg(b: &[u8]) -> Option<Vec<u8>> {
    let mut parts: Vec<(u8, u8, &[u8])> = Vec::new();
    for (_, data, _) in jpeg_segments(b).filter(|s| s.0 == 0xe2) {
        if let Some([number, count, rest @ ..]) = data.strip_prefix(JPEG_ICC) {
            parts.push((*number, *count, rest));
        }
    }
    parts.sort_by_key(|p| p.0);
    let count = parts.first()?.1;
    let complete = parts.len() == count as usize && parts.iter().enumerate().all(|(i, p)| p.0 as usize == i + 1 && p.1 == count);
    complete.then(|| parts.iter().flat_map(|p| p.2).copied().collect())
}

fn write_jpeg(b: &[u8], icc: &[u8]) -> Option<Vec<u8>> {
    let count = u8::try_from(icc.len().div_ceil(JPEG_PART)).ok()?;
    // JFIF and Exif data must stay at the start.
    let at = jpeg_segments(b).find(|s| !matches!(s.0, 0xe0 | 0xe1))?.2;
    let mut out = b[..at].to_vec();
    for (i, data) in icc.chunks(JPEG_PART).enumerate() {
        out.extend([0xff, 0xe2]);
        out.extend(((2 + JPEG_ICC.len() + 2 + data.len()) as u16).to_be_bytes());
        out.extend(JPEG_ICC);
        out.extend([i as u8 + 1, count]);
        out.extend(data);
    }
    out.extend(&b[at..]);
    Some(out)
}

/// The first image directory of a TIFF or BigTIFF file.
struct Tiff<'a> {
    b: &'a [u8],
    big_endian: bool,
    big: bool,
    /// Offset of the first entry, number of entries.
    entries: (usize, usize),
}

impl<'a> Tiff<'a> {
    fn open(b: &'a [u8]) -> Option<Tiff<'a>> {
        let mut t = Tiff { b, big_endian: b.first()? == &b'M', big: false, entries: (0, 0) };
        t.big = t.uint(2, 2)? == 43;
        let ifd = if t.big { t.uint(8, 8)? } else { t.uint(4, 4)? };
        let width = if t.big { 8 } else { 2 };
        let n = t.uint(ifd, width)?;
        let first = ifd.checked_add(width)?;
        part(b, first, n.checked_mul(t.entry_size())?)?;
        t.entries = (first, n);
        Some(t)
    }

    fn entry_size(&self) -> usize {
        if self.big { 20 } else { 12 }
    }

    fn uint(&self, at: usize, width: usize) -> Option<usize> {
        let bytes = part(self.b, at, width)?;
        let add = |v: u64, x: &u8| v << 8 | *x as u64;
        let v = if self.big_endian { bytes.iter().fold(0, add) } else { bytes.iter().rev().fold(0, add) };
        usize::try_from(v).ok()
    }

    /// Offset of the entry for a tag.
    fn find(&self, tag: u16) -> Option<usize> {
        (0..self.entries.1).map(|i| self.entries.0 + i * self.entry_size()).find(|&e| self.uint(e, 2) == Some(tag as usize))
    }

    /// The first value of a tag with 16-bit or 32-bit numbers.
    fn number(&self, tag: u16) -> Option<usize> {
        let e = self.find(tag)?;
        let value = e + if self.big { 12 } else { 8 };
        self.uint(value, if self.uint(e + 2, 2)? == 3 { 2 } else { 4 })
    }

    /// The bytes of a tag with the type BYTE or UNDEFINED.
    fn data(&self, tag: u16) -> Option<Vec<u8>> {
        let e = self.find(tag)?;
        let width = if self.big { 8 } else { 4 };
        let len = self.uint(e + 4, width)?;
        if !matches!(self.uint(e + 2, 2)?, 1 | 7) || len <= width || len > MAX_PROFILE_BYTES {
            return None;
        }
        part(self.b, self.uint(e + 4 + width, width)?, len).map(<[u8]>::to_vec)
    }
}

/// Appends the profile and a new directory. All offsets of the old data stay valid.
fn write_tiff(b: &[u8], icc: &[u8]) -> Option<Vec<u8>> {
    let t = Tiff::open(b)?;
    if t.big {
        return None;
    }
    let n16 = |v: u16| if t.big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    let n32 = |v: u32| if t.big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    let (first, n) = t.entries;
    let mut entries: Vec<(usize, Vec<u8>)> =
        (0..n).map(|i| first + 12 * i).map(|e| Some((t.uint(e, 2)?, part(b, e, 12)?.to_vec()))).collect::<Option<_>>()?;
    let mut out = b.to_vec();
    out.resize(out.len().next_multiple_of(2), 0);
    let mut entry = n16(TIFF_ICC).to_vec();
    entry.extend(n16(7));
    entry.extend(n32(icc.len() as u32));
    entry.extend(n32(u32::try_from(out.len()).ok()?));
    out.extend(icc);
    out.resize(out.len().next_multiple_of(2), 0);
    entries.retain(|e| e.0 != TIFF_ICC as usize);
    let place = entries.partition_point(|e| e.0 < TIFF_ICC as usize);
    entries.insert(place, (TIFF_ICC as usize, entry));
    let ifd = u32::try_from(out.len()).ok()?;
    out.extend(n16(u16::try_from(entries.len()).ok()?));
    entries.iter().for_each(|e| out.extend(&e.1));
    out.extend(part(b, first + 12 * n, 4)?);
    out[4..8].copy_from_slice(&n32(ifd));
    Some(out)
}

fn webp_chunks(b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut at = 12;
    std::iter::from_fn(move || {
        let kind: [u8; 4] = part(b, at, 4)?.try_into().ok()?;
        let len = le32(b, at + 4)?;
        let data = part(b, at + 8, len)?;
        at = at + 8 + len + len % 2;
        Some((kind, data))
    })
}

fn write_webp(b: &[u8], icc: &[u8]) -> Option<Vec<u8>> {
    let (width, height, alpha) = webp_size(b)?;
    let extended = webp_chunks(b).find(|c| &c.0 == b"VP8X").map(|c| c.1.to_vec());
    // Without the extended header, the file has only one chunk with pixels.
    let mut head = extended.unwrap_or_else(|| {
        let mut h = vec![if alpha { 0x10 } else { 0 }, 0, 0, 0];
        h.extend(&(width - 1).to_le_bytes()[..3]);
        h.extend(&(height - 1).to_le_bytes()[..3]);
        h
    });
    *head.first_mut()? |= 0x20;
    let mut out = b[..12].to_vec();
    let mut add = |kind: &[u8; 4], data: &[u8]| {
        out.extend(kind);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out.resize(out.len().next_multiple_of(2), 0);
    };
    add(b"VP8X", &head);
    add(b"ICCP", icc);
    webp_chunks(b).filter(|c| &c.0 != b"VP8X").for_each(|c| add(&c.0, c.1));
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(out)
}

/// Width, height and the alpha flag of a WebP file.
fn webp_size(b: &[u8]) -> Option<(u32, u32, bool)> {
    let (kind, d) = webp_chunks(b).find(|c| matches!(&c.0, b"VP8 " | b"VP8L" | b"VP8X"))?;
    let size = match &kind {
        b"VP8L" => {
            let v = le32(d, 1)? as u32;
            ((v & 0x3fff) + 1, (v >> 14 & 0x3fff) + 1, v >> 28 & 1 == 1)
        }
        b"VP8 " => ((*d.get(6)? as u32 | (*d.get(7)? as u32) << 8) & 0x3fff, (*d.get(8)? as u32 | (*d.get(9)? as u32) << 8) & 0x3fff, false),
        _ => (1, 1, false),
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// Start and end of the image resources of a PSD file.
fn psd_resources(b: &[u8]) -> Option<(usize, usize)> {
    let at = 26usize.checked_add(4)?.checked_add(be32(b, 26)?)?;
    let len = be32(b, at)?;
    let start = at + 4;
    (start.checked_add(len)? <= b.len()).then_some((start, start + len))
}

fn psd_blocks(b: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        part(b, at, 4)?;
        let id = be16(b, at + 4)? as u16;
        let name = 1 + *b.get(at + 6)? as usize;
        let data_at = at + 6 + name.next_multiple_of(2) + 4;
        let len = be32(b, data_at - 4)?;
        let data = part(b, data_at, len)?;
        at = data_at + len.next_multiple_of(2);
        Some((id, data))
    })
}

fn write_psd(b: &[u8], icc: &[u8]) -> Option<Vec<u8>> {
    let (start, end) = psd_resources(b)?;
    let mut out = b[..end].to_vec();
    out.extend(b"8BIM");
    out.extend(PSD_ICC.to_be_bytes());
    out.extend([0, 0]);
    out.extend((icc.len() as u32).to_be_bytes());
    out.extend(icc);
    out.resize(out.len() + icc.len() % 2, 0);
    let len = u32::try_from(out.len() - start).ok()?;
    out[start - 4..start].copy_from_slice(&len.to_be_bytes());
    out.extend(&b[end..]);
    Some(out)
}
