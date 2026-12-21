// AUTO-GENERATED from crates/format (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle L3 image and native `.rcraft` document codecs:
/// - `.rcraft` (`RCRF` magic): lossless multi-layer binary document format
/// - PPM (P6) encode/decode
/// - BMP (24/32-bit uncompressed) encode
/// - PNG (RFC 1950/1951 stored + CRC32 + Adler-32) encode

use std::vec::Vec;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::raster::Surface;

pub const RCRF_MAGIC_0: u8 = b'R';
pub const RCRF_MAGIC_1: u8 = b'C';
pub const RCRF_MAGIC_2: u8 = b'R';
pub const RCRF_MAGIC_3: u8 = b'F';
pub const RCRF_VERSION: u32 = 1;

fn push_u32_le(out: &mut Vec<u8>, v: u32) {
    out.push((v & 255) as u8);
    out.push(((v >> 8) & 255) as u8);
    out.push(((v >> 16) & 255) as u8);
    out.push(((v >> 24) & 255) as u8);
}

fn push_u32_be(out: &mut Vec<u8>, v: u32) {
    out.push(((v >> 24) & 255) as u8);
    out.push(((v >> 16) & 255) as u8);
    out.push(((v >> 8) & 255) as u8);
    out.push((v & 255) as u8);
}

fn push_u16_le(out: &mut Vec<u8>, v: u16) {
    out.push((v & 255) as u8);
    out.push(((v >> 8) & 255) as u8);
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    if off + 4 > data.len() {
        return None;
    }
    Some(
        (data[off] as u32)
            | ((data[off + 1] as u32) << 8)
            | ((data[off + 2] as u32) << 16)
            | ((data[off + 3] as u32) << 24),
    )
}

fn push_dec_u32(out: &mut Vec<u8>, mut n: u32) {
    if n == 0 {
        out.push(b'0');
        return;
    }
    let mut digits = [0u8; 10];
    let mut len: usize = 0;
    while n > 0 {
        digits[len] = b'0' + (n % 10) as u8;
        n /= 10;
        len += 1;
    }
    while len > 0 {
        len -= 1;
        out.push(digits[len]);
    }
}

/// Computes aligned 24-bit BMP row stride (multiple of 4 bytes).
pub fn bmp_row_stride(w: u32) -> u32
{
    let raw = w * 3;
    let rem = raw % 4;
    if rem == 0 { raw } else { raw + (4 - rem) }
}

/// Encodes a `Surface` as a P6 binary PPM image.
pub fn encode_ppm(surf: &Surface) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + (surf.w as usize) * (surf.h as usize) * 3);
    out.extend_from_slice(b"P6\n");
    push_dec_u32(&mut out, surf.w);
    out.push(b' ');
    push_dec_u32(&mut out, surf.h);
    out.extend_from_slice(b"\n255\n");
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            let p = surf.get_pixel(x, y);
            out.push(p.r);
            out.push(p.g);
            out.push(p.b);
            x += 1;
        }
        y += 1;
    }
    out
}

/// Encodes a `Surface` as a 24-bit uncompressed BMP image.
pub fn encode_bmp24(surf: &Surface) -> Vec<u8> {
    let stride = bmp_row_stride(surf.w);
    let img_bytes = stride * surf.h;
    let file_size = 54 + img_bytes;
    let mut out = Vec::with_capacity(file_size as usize);
    out.push(b'B');
    out.push(b'M');
    push_u32_le(&mut out, file_size);
    push_u32_le(&mut out, 0);
    push_u32_le(&mut out, 54);
    push_u32_le(&mut out, 40);
    push_u32_le(&mut out, surf.w);
    push_u32_le(&mut out, surf.h);
    push_u16_le(&mut out, 1);
    push_u16_le(&mut out, 24);
    push_u32_le(&mut out, 0);
    push_u32_le(&mut out, img_bytes);
    push_u32_le(&mut out, 2835);
    push_u32_le(&mut out, 2835);
    push_u32_le(&mut out, 0);
    push_u32_le(&mut out, 0);
    let pad = stride - surf.w * 3;
    let mut row: u32 = 0;
    while row < surf.h {
        let y = surf.h - 1 - row;
        let mut x: u32 = 0;
        while x < surf.w {
            let p = surf.get_pixel(x, y);
            out.push(p.b);
            out.push(p.g);
            out.push(p.r);
            x += 1;
        }
        let mut k: u32 = 0;
        while k < pad {
            out.push(0);
            k += 1;
        }
        row += 1;
    }
    out
}

/// Computes IEEE 802.3 CRC-32 (non-generic, branch-free loop for Stage-0 speed).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffffffffu32;
    let mut i: usize = 0;
    while i < data.len() {
        crc ^= data[i] as u32;
        let mut b: u32 = 0;
        while b < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb88320u32;
            } else {
                crc >>= 1;
            }
            b += 1;
        }
        i += 1;
    }
    crc ^ 0xffffffffu32
}

/// Computes RFC 1950 Adler-32 checksum.
pub fn adler32(data: &[u8]) -> u32 {
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    let mut i: usize = 0;
    while i < data.len() {
        s1 = (s1 + (data[i] as u32)) % 65521u32;
        s2 = (s2 + s1) % 65521u32;
        i += 1;
    }
    (s2 << 16) | s1
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8], payload: &[u8]) {
    push_u32_be(out, payload.len() as u32);
    let crc_start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let sum = crc32(out.as_slice().split_at(crc_start).1);
    push_u32_be(out, sum);
}

/// Encodes an RGBA8 `Surface` as a valid standalone PNG using RFC 1950/1951 stored blocks.
pub fn encode_png_rgba(surf: &Surface) -> Vec<u8> {
    let mut out = Vec::new();
    let sig: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&sig);
    let mut ihdr = Vec::new();
    push_u32_be(&mut ihdr, surf.w);
    push_u32_be(&mut ihdr, surf.h);
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    push_png_chunk(&mut out, b"IHDR", ihdr.as_slice());

    // Build filtered scanlines (filter 0 = None)
    let row_len = (surf.w as usize) * 4;
    let mut raw = Vec::with_capacity((row_len + 1) * (surf.h as usize));
    let mut y: u32 = 0;
    while y < surf.h {
        raw.push(0);
        let start = (y as usize) * row_len;
        let mut x: usize = 0;
        while x < row_len {
            if start + x < surf.data.len() {
                raw.push(surf.data[start + x]);
            } else {
                raw.push(0);
            }
            x += 1;
        }
        y += 1;
    }

    // Wrap in zlib (CMF=0x78, FLG=0x01 -> (0x78*256 + 0x01) % 31 == 0!) + stored DEFLATE blocks
    let mut z = Vec::new();
    z.push(0x78);
    z.push(0x01);
    let mut pos: usize = 0;
    while pos < raw.len() {
        let rem = raw.len() - pos;
        let chunk = if rem > 65535 { 65535 } else { rem };
        let is_last = pos + chunk >= raw.len();
        z.push(if is_last { 1 } else { 0 });
        let len = chunk as u16;
        let nlen = 65535u16 - len;
        push_u16_le(&mut z, len);
        push_u16_le(&mut z, nlen);
        let end = pos + chunk;
        let mut i = pos;
        while i < end {
            z.push(raw[i]);
            i += 1;
        }
        pos = end;
    }
    push_u32_be(&mut z, adler32(raw.as_slice()));
    push_png_chunk(&mut out, b"IDAT", z.as_slice());
    push_png_chunk(&mut out, b"IEND", b"");
    out
}

/// Encodes a full layered `Document` in native `.rcraft` (`RCRF` v1) binary format.
pub fn encode_rcraft(doc: &Document) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(RCRF_MAGIC_0);
    out.push(RCRF_MAGIC_1);
    out.push(RCRF_MAGIC_2);
    out.push(RCRF_MAGIC_3);
    push_u32_le(&mut out, RCRF_VERSION);
    push_u32_le(&mut out, doc.w);
    push_u32_le(&mut out, doc.h);
    push_u32_le(&mut out, doc.ppi);
    push_u32_le(&mut out, doc.layers.len() as u32);
    push_u32_le(&mut out, doc.active_layer as u32);
    let mut i: usize = 0;
    while i < doc.layers.len() {
        let l = &doc.layers[i];
        push_u32_le(&mut out, l.id);
        out.push(l.kind.to_u8());
        out.push(l.blend.to_u8());
        out.push(l.opacity);
        out.push(l.fill_opacity);
        out.push(if l.flags.visible { 1 } else { 0 });
        out.push(if l.flags.clipped { 1 } else { 0 });
        out.push(if l.has_mask { 1 } else { 0 });
        out.push(if l.has_pixels { 1 } else { 0 });
        push_u32_le(&mut out, l.offset_x as u32);
        push_u32_le(&mut out, l.offset_y as u32);
        push_u32_le(&mut out, l.name.len() as u32);
        out.extend_from_slice(l.name.as_slice());
        if l.has_pixels {
            push_u32_le(&mut out, l.pixels.w);
            push_u32_le(&mut out, l.pixels.h);
            push_u32_le(&mut out, l.pixels.data.len() as u32);
            out.extend_from_slice(l.pixels.data.as_slice());
        }
        if l.has_mask {
            push_u32_le(&mut out, l.mask.w);
            push_u32_le(&mut out, l.mask.h);
            push_u32_le(&mut out, l.mask.data.len() as u32);
            out.extend_from_slice(l.mask.data.as_slice());
        }
        i += 1;
    }
    out
}

/// Decodes a native `.rcraft` (`RCRF` v1) binary document safely (bounds-checked on every read).
pub fn decode_rcraft(data: &[u8]) -> Option<Document> {
    if data.len() < 28 {
        return None;
    }
    if data[0] != RCRF_MAGIC_0 || data[1] != RCRF_MAGIC_1 || data[2] != RCRF_MAGIC_2 || data[3] != RCRF_MAGIC_3 {
        return None;
    }
    let ver = read_u32_le(data, 4)?;
    if ver != RCRF_VERSION {
        return None;
    }
    let w = read_u32_le(data, 8)?;
    let h = read_u32_le(data, 12)?;
    let ppi = read_u32_le(data, 16)?;
    let layer_count = read_u32_le(data, 20)?;
    let active = read_u32_le(data, 24)?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 || layer_count > 1024 {
        return None;
    }
    let mut doc = Document::new(w, h, Rgba8::transparent());
    doc.ppi = ppi;
    doc.layers = Vec::new();
    let mut off: usize = 28;
    let mut li: u32 = 0;
    while li < layer_count {
        let id = read_u32_le(data, off)?;
        off += 4;
        if off + 8 > data.len() {
            return None;
        }
        let kind = LayerKind::from_u8(data[off]);
        let blend = BlendMode::from_u8(data[off + 1]);
        let opacity = data[off + 2];
        let fill_opacity = data[off + 3];
        let visible = data[off + 4] != 0;
        let clipped = data[off + 5] != 0;
        let has_mask = data[off + 6] != 0;
        let has_pixels = data[off + 7] != 0;
        off += 8;
        let ox = read_u32_le(data, off)? as i32;
        off += 4;
        let oy = read_u32_le(data, off)? as i32;
        off += 4;
        let nlen = read_u32_le(data, off)? as usize;
        off += 4;
        if off + nlen > data.len() {
            return None;
        }
        let mut nm = Vec::new();
        let mut ni: usize = 0;
        while ni < nlen {
            nm.push(data[off + ni]);
            ni += 1;
        }
        off += nlen;
        let mut layer = Layer::new_raster(id, nm.as_slice(), 1, 1, Rgba8::transparent());
        layer.kind = kind;
        layer.blend = blend;
        layer.opacity = opacity;
        layer.fill_opacity = fill_opacity;
        layer.flags.visible = visible;
        layer.flags.clipped = clipped;
        layer.offset_x = ox;
        layer.offset_y = oy;
        layer.has_pixels = has_pixels;
        layer.has_mask = has_mask;
        if has_pixels {
            let pw = read_u32_le(data, off)?;
            let ph = read_u32_le(data, off + 4)?;
            let plen = read_u32_le(data, off + 8)? as usize;
            off += 12;
            if off + plen > data.len() || pw == 0 || ph == 0 {
                return None;
            }
            let mut surf = Surface::blank(pw, ph);
            let mut pi: usize = 0;
            while pi < plen && pi < surf.data.len() {
                surf.data[pi] = data[off + pi];
                pi += 1;
            }
            off += plen;
            layer.pixels = surf;
        }
        if has_mask {
            let mw = read_u32_le(data, off)?;
            let mh = read_u32_le(data, off + 4)?;
            let mlen = read_u32_le(data, off + 8)? as usize;
            off += 12;
            if off + mlen > data.len() || mw == 0 || mh == 0 {
                return None;
            }
            let mut mask = crate::rt_core::raster::Mask8::new(mw, mh, 0);
            let mut mi: usize = 0;
            while mi < mlen && mi < mask.data.len() {
                mask.data[mi] = data[off + mi];
                mi += 1;
            }
            off += mlen;
            layer.mask = mask;
        }
        if id >= doc.next_layer_id {
            doc.next_layer_id = id + 1;
        }
        doc.layers.push(layer);
        li += 1;
    }
    if doc.layers.len() > 0 && (active as usize) < doc.layers.len() {
        doc.active_layer = active as usize;
    } else {
        doc.active_layer = 0;
    }
    Some(doc)
}
