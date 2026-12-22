// AUTO-GENERATED from crates/psd (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle clean-room layered Adobe Photoshop PSD (`8BPS` v1) reader and writer (L3).
/// Implements header (26 bytes), Color Mode Data, Image Resources (`0x03ED` DPI),
/// Layer and Mask Information (bounds, channels, 28 blend mode keys, opacity, clipping,
/// visibility flags, Pascal name + `luni` UTF-16 name, Raw / PackBits RLE channels),
/// and planar Composite Merged Image Data fallback.

use std::vec::Vec;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::geom::{MAX_DIM, clamp_u32};
use crate::rt_core::raster::Surface;

fn push_u16_be(out: &mut Vec<u8>, v: u16) {
    out.push(((v >> 8) & 255) as u8);
    out.push((v & 255) as u8);
}

fn push_i16_be(out: &mut Vec<u8>, v: i16) {
    push_u16_be(out, v as u16);
}

fn push_u32_be(out: &mut Vec<u8>, v: u32) {
    out.push(((v >> 24) & 255) as u8);
    out.push(((v >> 16) & 255) as u8);
    out.push(((v >> 8) & 255) as u8);
    out.push((v & 255) as u8);
}

fn push_i32_be(out: &mut Vec<u8>, v: i32) {
    push_u32_be(out, v as u32);
}

fn read_u16_be(data: &[u8], off: usize) -> Option<u16> {
    if off + 2 > data.len() {
        return None;
    }
    Some(((data[off] as u16) << 8) | (data[off + 1] as u16))
}

fn read_i16_be(data: &[u8], off: usize) -> Option<i16> {
    match read_u16_be(data, off) {
        Some(v) => Some(v as i16),
        None => None,
    }
}

fn read_u32_be(data: &[u8], off: usize) -> Option<u32> {
    if off + 4 > data.len() {
        return None;
    }
    Some(
        ((data[off] as u32) << 24)
            | ((data[off + 1] as u32) << 16)
            | ((data[off + 2] as u32) << 8)
            | (data[off + 3] as u32),
    )
}

fn read_i32_be(data: &[u8], off: usize) -> Option<i32> {
    match read_u32_be(data, off) {
        Some(v) => Some(v as i32),
        None => None,
    }
}

fn key_eq(data: &[u8], off: usize, a: u8, b: u8, c: u8, d: u8) -> bool {
    off + 4 <= data.len()
        && data[off] == a
        && data[off + 1] == b
        && data[off + 2] == c
        && data[off + 3] == d
}

fn push_blend_psd_key(out: &mut Vec<u8>, b: BlendMode) {
    match b {
        BlendMode::PassThrough => out.extend_from_slice(b"pass"),
        BlendMode::Normal => out.extend_from_slice(b"norm"),
        BlendMode::Dissolve => out.extend_from_slice(b"diss"),
        BlendMode::Darken => out.extend_from_slice(b"dark"),
        BlendMode::Multiply => out.extend_from_slice(b"mul "),
        BlendMode::ColorBurn => out.extend_from_slice(b"idiv"),
        BlendMode::PaintNetColorBurn => out.extend_from_slice(b"idiv"),
        BlendMode::LinearBurn => out.extend_from_slice(b"lbrn"),
        BlendMode::DarkerColor => out.extend_from_slice(b"dkCl"),
        BlendMode::Lighten => out.extend_from_slice(b"lite"),
        BlendMode::Screen => out.extend_from_slice(b"scrn"),
        BlendMode::ColorDodge => out.extend_from_slice(b"div "),
        BlendMode::PaintNetColorDodge => out.extend_from_slice(b"div "),
        BlendMode::LinearDodge => out.extend_from_slice(b"lddg"),
        BlendMode::LighterColor => out.extend_from_slice(b"lgCl"),
        BlendMode::Overlay => out.extend_from_slice(b"over"),
        BlendMode::SoftLight => out.extend_from_slice(b"sLit"),
        BlendMode::HardLight => out.extend_from_slice(b"hLit"),
        BlendMode::VividLight => out.extend_from_slice(b"vLit"),
        BlendMode::LinearLight => out.extend_from_slice(b"lLit"),
        BlendMode::PinLight => out.extend_from_slice(b"pLit"),
        BlendMode::HardMix => out.extend_from_slice(b"hMix"),
        BlendMode::Difference => out.extend_from_slice(b"diff"),
        BlendMode::Exclusion => out.extend_from_slice(b"smud"),
        BlendMode::Subtract => out.extend_from_slice(b"fsub"),
        BlendMode::Divide => out.extend_from_slice(b"fdiv"),
        BlendMode::Hue => out.extend_from_slice(b"hue "),
        BlendMode::Saturation => out.extend_from_slice(b"sat "),
        BlendMode::Color => out.extend_from_slice(b"colr"),
        BlendMode::Luminosity => out.extend_from_slice(b"lum "),
        _ => out.extend_from_slice(b"norm"),
    }
}

pub fn psd_key_to_blend(data: &[u8], off: usize) -> BlendMode {
    if key_eq(data, off, b'p', b'a', b's', b's') { return BlendMode::PassThrough; }
    if key_eq(data, off, b'n', b'o', b'r', b'm') { return BlendMode::Normal; }
    if key_eq(data, off, b'd', b'i', b's', b's') { return BlendMode::Dissolve; }
    if key_eq(data, off, b'd', b'a', b'r', b'k') { return BlendMode::Darken; }
    if key_eq(data, off, b'm', b'u', b'l', b' ') { return BlendMode::Multiply; }
    if key_eq(data, off, b'i', b'd', b'i', b'v') { return BlendMode::ColorBurn; }
    if key_eq(data, off, b'l', b'b', b'r', b'n') { return BlendMode::LinearBurn; }
    if key_eq(data, off, b'd', b'k', b'C', b'l') { return BlendMode::DarkerColor; }
    if key_eq(data, off, b'l', b'i', b't', b'e') { return BlendMode::Lighten; }
    if key_eq(data, off, b's', b'c', b'r', b'n') { return BlendMode::Screen; }
    if key_eq(data, off, b'd', b'i', b'v', b' ') { return BlendMode::ColorDodge; }
    if key_eq(data, off, b'l', b'd', b'd', b'g') { return BlendMode::LinearDodge; }
    if key_eq(data, off, b'l', b'g', b'C', b'l') { return BlendMode::LighterColor; }
    if key_eq(data, off, b'o', b'v', b'e', b'r') { return BlendMode::Overlay; }
    if key_eq(data, off, b's', b'L', b'i', b't') { return BlendMode::SoftLight; }
    if key_eq(data, off, b'h', b'L', b'i', b't') { return BlendMode::HardLight; }
    if key_eq(data, off, b'v', b'L', b'i', b't') { return BlendMode::VividLight; }
    if key_eq(data, off, b'l', b'L', b'i', b't') { return BlendMode::LinearLight; }
    if key_eq(data, off, b'p', b'L', b'i', b't') { return BlendMode::PinLight; }
    if key_eq(data, off, b'h', b'M', b'i', b'x') { return BlendMode::HardMix; }
    if key_eq(data, off, b'd', b'i', b'f', b'f') { return BlendMode::Difference; }
    if key_eq(data, off, b's', b'm', b'u', b'd') { return BlendMode::Exclusion; }
    if key_eq(data, off, b'f', b's', b'u', b'b') { return BlendMode::Subtract; }
    if key_eq(data, off, b'f', b'd', b'i', b'v') { return BlendMode::Divide; }
    if key_eq(data, off, b'h', b'u', b'e', b' ') { return BlendMode::Hue; }
    if key_eq(data, off, b's', b'a', b't', b' ') { return BlendMode::Saturation; }
    if key_eq(data, off, b'c', b'o', b'l', b'r') { return BlendMode::Color; }
    if key_eq(data, off, b'l', b'u', b'm', b' ') { return BlendMode::Luminosity; }
    BlendMode::Normal
}

/// Computes PackBits run header byte for `run` in `3..=128` (`257 - run`).
pub fn packbits_run_header(run_len: u32) -> u8
{
    let r = clamp_u32(run_len, 3, 128);
    (257u32 - r) as u8
}

/// Computes PackBits literal header byte for `lit` in `1..=128` (`lit - 1`).
pub fn packbits_lit_header(lit_len: u32) -> u8
{
    let l = clamp_u32(lit_len, 1, 128);
    (l - 1u32) as u8
}

pub fn packbits_encode_row(row: &[u8], start_off: usize, row_len: usize, out: &mut Vec<u8>) {
    let end = if start_off + row_len <= row.len() { start_off + row_len } else { row.len() };
    let mut i = start_off;
    while i < end {
        let mut run: usize = 1;
        while i + run < end && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push(packbits_run_header(run as u32));
            out.push(row[i]);
            i += run;
        } else {
            let lit_start = i;
            i += 1;
            while i < end && i - lit_start < 128 {
                if i + 2 < end && row[i] == row[i + 1] && row[i] == row[i + 2] {
                    break;
                }
                i += 1;
            }
            let lit = i - lit_start;
            out.push(packbits_lit_header(lit as u32));
            let mut j = lit_start;
            while j < i {
                out.push(row[j]);
                j += 1;
            }
        }
    }
}

pub fn packbits_decode(src: &[u8], start_off: usize, src_len: usize, expected_len: usize) -> Vec<u8> {
    let end = if start_off + src_len <= src.len() { start_off + src_len } else { src.len() };
    let mut out: Vec<u8> = Vec::with_capacity(expected_len);
    let mut i = start_off;
    while i < end && out.len() < expected_len {
        let header = src[i] as i8;
        i += 1;
        if header >= 0 {
            let count = (header as usize) + 1;
            let mut c: usize = 0;
            while c < count && i < end && out.len() < expected_len {
                out.push(src[i]);
                i += 1;
                c += 1;
            }
        } else if header != -128 {
            let count = (1 - (header as i32)) as usize;
            if i >= end {
                break;
            }
            let val = src[i];
            i += 1;
            let mut c: usize = 0;
            while c < count && out.len() < expected_len {
                out.push(val);
                c += 1;
            }
        }
    }
    while out.len() < expected_len {
        out.push(0);
    }
    out
}

fn encode_plane_rle(plane: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut counts: Vec<u8> = Vec::with_capacity(h * 2);
    let mut body: Vec<u8> = Vec::new();
    let mut y: usize = 0;
    while y < h {
        let before = body.len();
        packbits_encode_row(plane, y * w, w, &mut body);
        let rlen = (body.len() - before) as u16;
        push_u16_be(&mut counts, rlen);
        y += 1;
    }
    let mut out: Vec<u8> = Vec::with_capacity(2 + counts.len() + body.len());
    push_u16_be(&mut out, 1);
    out.extend_from_slice(counts.as_slice());
    out.extend_from_slice(body.as_slice());
    out
}

/// Length from `a` to `b`: 0 if `b` is not after `a`, and at most `MAX_DIM`. The values come from
/// a file, so the difference needs 64 bits.
fn side_len(a: i32, b: i32) -> usize {
    let d = (b as i64) - (a as i64);
    if d <= 0 {
        0
    } else if d > (MAX_DIM as i64) {
        MAX_DIM as usize
    } else {
        d as usize
    }
}

fn decode_channel_data(data: &[u8], start_off: usize, w: usize, h: usize) -> Option<(Vec<u8>, usize)> {
    let comp = match read_u16_be(data, start_off) {
        Some(v) => v,
        None => return None,
    };
    let mut off = start_off + 2;
    let total = w * h;
    if comp == 0 {
        if off + total > data.len() {
            return None;
        }
        let mut out: Vec<u8> = Vec::with_capacity(total);
        let mut i: usize = 0;
        while i < total {
            out.push(data[off + i]);
            i += 1;
        }
        return Some((out, off + total));
    }
    if comp == 1 {
        let mut row_lens: Vec<usize> = Vec::with_capacity(h);
        let mut y: usize = 0;
        while y < h {
            let rl = match read_u16_be(data, off) {
                Some(v) => v as usize,
                None => return None,
            };
            row_lens.push(rl);
            off += 2;
            y += 1;
        }
        let mut out: Vec<u8> = Vec::with_capacity(total);
        let mut ry: usize = 0;
        while ry < h {
            let rlen = row_lens[ry];
            if off + rlen > data.len() {
                return None;
            }
            let row = packbits_decode(data, off, rlen, w);
            out.extend_from_slice(row.as_slice());
            off += rlen;
            ry += 1;
        }
        return Some((out, off));
    }
    None
}

/// Decodes UTF-8 bytes into UTF-16BE code units for PSD `luni` tagged blocks.
fn push_utf8_as_utf16be(out: &mut Vec<u8>, name: &[u8]) -> usize {
    let mut count: usize = 0;
    let mut i: usize = 0;
    let n = name.len();
    while i < n {
        let b0 = name[i] as u32;
        if b0 < 128 {
            push_u16_be(out, b0 as u16);
            count += 1;
            i += 1;
        } else if (b0 & 224) == 192 && i + 1 < n {
            let cp = ((b0 & 31) << 6) | ((name[i + 1] as u32) & 63);
            push_u16_be(out, cp as u16);
            count += 1;
            i += 2;
        } else if (b0 & 240) == 224 && i + 2 < n {
            let cp = ((b0 & 15) << 12) | (((name[i + 1] as u32) & 63) << 6) | ((name[i + 2] as u32) & 63);
            push_u16_be(out, cp as u16);
            count += 1;
            i += 3;
        } else if (b0 & 248) == 240 && i + 3 < n {
            let cp = ((b0 & 7) << 18)
                | (((name[i + 1] as u32) & 63) << 12)
                | (((name[i + 2] as u32) & 63) << 6)
                | ((name[i + 3] as u32) & 63);
            let adj = cp - 65536;
            push_u16_be(out, (55296 + (adj >> 10)) as u16);
            push_u16_be(out, (56320 + (adj & 1023)) as u16);
            count += 2;
            i += 4;
        } else {
            push_u16_be(out, 63);
            count += 1;
            i += 1;
        }
    }
    count
}

fn push_channel_entry(
    layer_records: &mut Vec<u8>,
    layer_channels_blob: &mut Vec<u8>,
    cid: i16,
    enc: &[u8],
) {
    push_i16_be(layer_records, cid);
    push_u32_be(layer_records, enc.len() as u32);
    layer_channels_blob.extend_from_slice(enc);
}

/// Encodes a layered `Document` as a real Adobe Photoshop `.psd` file (`8BPS` v1, RLE PackBits).
pub fn encode_psd(doc: &Document) -> Vec<u8> {
    let flat = composite_document(doc);
    let mut out: Vec<u8> = Vec::new();

    // 1. Header (26 bytes)
    out.extend_from_slice(b"8BPS");
    push_u16_be(&mut out, 1);
    let mut r_i: usize = 0;
    while r_i < 6 {
        out.push(0);
        r_i += 1;
    }
    push_u16_be(&mut out, 4);
    push_u32_be(&mut out, doc.h);
    push_u32_be(&mut out, doc.w);
    push_u16_be(&mut out, 8);
    push_u16_be(&mut out, 3);

    // 2. Color Mode Data (empty for RGB)
    push_u32_be(&mut out, 0);

    // 3. Image Resources (ResolutionInfo 0x03ED)
    let mut res_block: Vec<u8> = Vec::new();
    // The file has 16 bits for the whole part of the resolution.
    let dpi_val = clamp_u32(doc.ppi, 72, 65535);
    let dpi_fixed = dpi_val << 16;
    res_block.extend_from_slice(b"8BIM");
    push_u16_be(&mut res_block, 1005);
    res_block.push(0);
    res_block.push(0);
    push_u32_be(&mut res_block, 16);
    push_u32_be(&mut res_block, dpi_fixed);
    push_u16_be(&mut res_block, 1);
    push_u16_be(&mut res_block, 1);
    push_u32_be(&mut res_block, dpi_fixed);
    push_u16_be(&mut res_block, 1);
    push_u16_be(&mut res_block, 1);
    push_u32_be(&mut out, res_block.len() as u32);
    out.extend_from_slice(res_block.as_slice());

    // 4. Layer and Mask Information
    let mut layer_records: Vec<u8> = Vec::new();
    let mut layer_channels_blob: Vec<u8> = Vec::new();
    let mut raster_count: i16 = 0;
    let mut li: usize = 0;
    while li < doc.layers.len() {
        let l = &doc.layers[li];
        if l.has_pixels && l.pixels.w > 0 && l.pixels.h > 0 {
            raster_count += 1;
            let lw = l.pixels.w as usize;
            let lh = l.pixels.h as usize;
            let total = lw * lh;
            let mut ch_r: Vec<u8> = Vec::with_capacity(total);
            let mut ch_g: Vec<u8> = Vec::with_capacity(total);
            let mut ch_b: Vec<u8> = Vec::with_capacity(total);
            let mut ch_a: Vec<u8> = Vec::with_capacity(total);
            let mut p: usize = 0;
            while p < total {
                let o = p * 4;
                ch_r.push(l.pixels.data[o]);
                ch_g.push(l.pixels.data[o + 1]);
                ch_b.push(l.pixels.data[o + 2]);
                ch_a.push(l.pixels.data[o + 3]);
                p += 1;
            }
            let enc_a = encode_plane_rle(ch_a.as_slice(), lw, lh);
            let enc_r = encode_plane_rle(ch_r.as_slice(), lw, lh);
            let enc_g = encode_plane_rle(ch_g.as_slice(), lw, lh);
            let enc_b = encode_plane_rle(ch_b.as_slice(), lw, lh);

            push_i32_be(&mut layer_records, l.offset_y);
            push_i32_be(&mut layer_records, l.offset_x);
            push_i32_be(&mut layer_records, l.offset_y + (l.pixels.h as i32));
            push_i32_be(&mut layer_records, l.offset_x + (l.pixels.w as i32));
            push_u16_be(&mut layer_records, 4);

            push_channel_entry(&mut layer_records, &mut layer_channels_blob, -1, enc_a.as_slice());
            push_channel_entry(&mut layer_records, &mut layer_channels_blob, 0, enc_r.as_slice());
            push_channel_entry(&mut layer_records, &mut layer_channels_blob, 1, enc_g.as_slice());
            push_channel_entry(&mut layer_records, &mut layer_channels_blob, 2, enc_b.as_slice());

            layer_records.extend_from_slice(b"8BIM");
            push_blend_psd_key(&mut layer_records, l.blend);
            layer_records.push(l.opacity);
            layer_records.push(if l.flags.clipped { 1 } else { 0 });
            let flags: u8 = if !l.flags.visible { 2 } else { 0 };
            layer_records.push(flags);
            layer_records.push(0);

            // Extra data: mask len (4) + blending ranges len (4) + Pascal name padded to 4 + `luni`
            let mut extra: Vec<u8> = Vec::new();
            push_u32_be(&mut extra, 0);
            push_u32_be(&mut extra, 0);
            let nlen = if l.name.len() > 255 { 255 } else { l.name.len() };
            extra.push(nlen as u8);
            let mut ni: usize = 0;
            while ni < nlen {
                extra.push(l.name[ni]);
                ni += 1;
            }
            while (extra.len() - 8) % 4 != 0 {
                extra.push(0);
            }
            let mut utf16_bytes: Vec<u8> = Vec::new();
            let u16_cnt = push_utf8_as_utf16be(&mut utf16_bytes, l.name.as_slice());
            let luni_len = 4 + utf16_bytes.len();
            let luni_pad = if luni_len % 2 == 1 { 1 } else { 0 };
            extra.extend_from_slice(b"8BIMluni");
            push_u32_be(&mut extra, (luni_len + luni_pad) as u32);
            push_u32_be(&mut extra, u16_cnt as u32);
            extra.extend_from_slice(utf16_bytes.as_slice());
            if luni_pad == 1 {
                extra.push(0);
            }
            push_u32_be(&mut layer_records, extra.len() as u32);
            layer_records.extend_from_slice(extra.as_slice());
        }
        li += 1;
    }

    let mut layer_info: Vec<u8> = Vec::new();
    push_i16_be(&mut layer_info, 0 - raster_count);
    layer_info.extend_from_slice(layer_records.as_slice());
    layer_info.extend_from_slice(layer_channels_blob.as_slice());
    if layer_info.len() % 2 == 1 {
        layer_info.push(0);
    }

    let mut lm_section: Vec<u8> = Vec::new();
    push_u32_be(&mut lm_section, layer_info.len() as u32);
    lm_section.extend_from_slice(layer_info.as_slice());
    push_u32_be(&mut lm_section, 0);
    push_u32_be(&mut out, lm_section.len() as u32);
    out.extend_from_slice(lm_section.as_slice());

    // 5. Composite Merged Image Data (RLE PackBits, planar R, G, B, A)
    let fw = flat.w as usize;
    let fh = flat.h as usize;
    let ftotal = fw * fh;
    let mut pr: Vec<u8> = Vec::with_capacity(ftotal);
    let mut pg: Vec<u8> = Vec::with_capacity(ftotal);
    let mut pb: Vec<u8> = Vec::with_capacity(ftotal);
    let mut pa: Vec<u8> = Vec::with_capacity(ftotal);
    let mut fi: usize = 0;
    while fi < ftotal {
        let o = fi * 4;
        pr.push(flat.data[o]);
        pg.push(flat.data[o + 1]);
        pb.push(flat.data[o + 2]);
        pa.push(flat.data[o + 3]);
        fi += 1;
    }
    push_u16_be(&mut out, 1);
    let mut row_counts: Vec<u8> = Vec::with_capacity(4 * fh * 2);
    let mut rle_body: Vec<u8> = Vec::new();
    let mut ch_i: usize = 0;
    while ch_i < 4 {
        let plane = if ch_i == 0 {
            pr.as_slice()
        } else if ch_i == 1 {
            pg.as_slice()
        } else if ch_i == 2 {
            pb.as_slice()
        } else {
            pa.as_slice()
        };
        let mut y: usize = 0;
        while y < fh {
            let start = rle_body.len();
            packbits_encode_row(plane, y * fw, fw, &mut rle_body);
            push_u16_be(&mut row_counts, (rle_body.len() - start) as u16);
            y += 1;
        }
        ch_i += 1;
    }
    out.extend_from_slice(row_counts.as_slice());
    out.extend_from_slice(rle_body.as_slice());
    out
}

#[derive(Clone, Debug)]
struct PsdLayerRec {
    top: i32,
    left: i32,
    lw: usize,
    lh: usize,
    ch_ids: Vec<i16>,
    ch_lens: Vec<usize>,
    blend: BlendMode,
    opacity: u8,
    clipped: bool,
    visible: bool,
    name: Vec<u8>,
}

/// Decodes a layered Adobe Photoshop `.psd` file (`8BPS` v1) into a `Document`.
pub fn decode_psd(data: &[u8]) -> Option<Document> {
    if data.len() < 26 || !key_eq(data, 0, b'8', b'B', b'P', b'S') {
        return None;
    }
    let ver = match read_u16_be(data, 4) { Some(v) => v, None => return None };
    if ver != 1 {
        return None;
    }
    let doc_channels = match read_u16_be(data, 12) { Some(v) => v as usize, None => return None };
    let h = match read_u32_be(data, 14) { Some(v) => v, None => return None };
    let w = match read_u32_be(data, 18) { Some(v) => v, None => return None };
    let depth = match read_u16_be(data, 22) { Some(v) => v, None => return None };
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || depth != 8 {
        return None;
    }

    let mut off: usize = 26;
    let cm_len = match read_u32_be(data, off) { Some(v) => v as usize, None => return None };
    if off + 4 + cm_len > data.len() {
        return None;
    }
    off += 4 + cm_len;
    let ir_len = match read_u32_be(data, off) { Some(v) => v as usize, None => return None };
    if off + 4 + ir_len > data.len() {
        return None;
    }
    off += 4 + ir_len;
    let lm_len = match read_u32_be(data, off) { Some(v) => v as usize, None => return None };
    off += 4;
    if off + lm_len > data.len() {
        return None;
    }
    let lm_end = off + lm_len;

    let mut doc = Document::new(w, h, Rgba8::transparent());
    let mut parsed_layers: Vec<Layer> = Vec::new();

    if lm_len >= 4 {
        let li_len = match read_u32_be(data, off) { Some(v) => v as usize, None => 0 };
        let mut lo = off + 4;
        if li_len >= 2 && lo + li_len <= data.len() {
            let raw_count = match read_i16_be(data, lo) { Some(v) => v, None => 0 };
            lo += 2;
            let count = (if raw_count < 0 { 0 - (raw_count as i32) } else { raw_count as i32 }) as usize;
            if count > 0 && count <= 512 {
                let mut recs: Vec<PsdLayerRec> = Vec::with_capacity(count);
                let mut ok_meta = true;
                let mut ri: usize = 0;
                while ri < count {
                    if lo + 18 > data.len() {
                        ok_meta = false;
                        break;
                    }
                    let top = match read_i32_be(data, lo) { Some(v) => v, None => { ok_meta = false; break; } };
                    let left = match read_i32_be(data, lo + 4) { Some(v) => v, None => { ok_meta = false; break; } };
                    let bottom = match read_i32_be(data, lo + 8) { Some(v) => v, None => { ok_meta = false; break; } };
                    let right = match read_i32_be(data, lo + 12) { Some(v) => v, None => { ok_meta = false; break; } };
                    let ch_cnt = match read_u16_be(data, lo + 16) { Some(v) => v as usize, None => { ok_meta = false; break; } };
                    lo += 18;
                    let mut ch_ids: Vec<i16> = Vec::with_capacity(ch_cnt);
                    let mut ch_lens: Vec<usize> = Vec::with_capacity(ch_cnt);
                    let mut ci: usize = 0;
                    while ci < ch_cnt {
                        if lo + 6 > data.len() {
                            ok_meta = false;
                            break;
                        }
                        let cid = match read_i16_be(data, lo) { Some(v) => v, None => { ok_meta = false; break; } };
                        let cl = match read_u32_be(data, lo + 2) { Some(v) => v as usize, None => { ok_meta = false; break; } };
                        ch_ids.push(cid);
                        ch_lens.push(cl);
                        lo += 6;
                        ci += 1;
                    }
                    if !ok_meta || lo + 16 > data.len() {
                        ok_meta = false;
                        break;
                    }
                    let blend = psd_key_to_blend(data, lo + 4);
                    let opacity = data[lo + 8];
                    let clipped = data[lo + 9] != 0;
                    let flags = data[lo + 10];
                    let visible = (flags & 2) == 0;
                    let extra_len = match read_u32_be(data, lo + 12) { Some(v) => v as usize, None => { ok_meta = false; break; } };
                    lo += 16;
                    let extra_end = lo + extra_len;
                    if extra_end > data.len() {
                        ok_meta = false;
                        break;
                    }
                    let mut eo = lo;
                    let mut name: Vec<u8> = Vec::new();
                    name.extend_from_slice(b"Layer");
                    if eo + 4 <= extra_end {
                        let mlen = match read_u32_be(data, eo) { Some(v) => v as usize, None => 0 };
                        eo += 4 + mlen;
                    }
                    if eo + 4 <= extra_end {
                        let blen = match read_u32_be(data, eo) { Some(v) => v as usize, None => 0 };
                        eo += 4 + blen;
                    }
                    if eo < extra_end {
                        let nlen = data[eo] as usize;
                        if eo + 1 + nlen <= extra_end && nlen > 0 {
                            name = Vec::with_capacity(nlen);
                            let mut ni: usize = 0;
                            while ni < nlen {
                                name.push(data[eo + 1 + ni]);
                                ni += 1;
                            }
                        }
                    }
                    lo = extra_end;
                    let lw = side_len(left, right);
                    let lh = side_len(top, bottom);
                    recs.push(PsdLayerRec { top, left, lw, lh, ch_ids, ch_lens, blend, opacity, clipped, visible, name });
                    ri += 1;
                }
                if ok_meta {
                    let mut idx: usize = 0;
                    while idx < recs.len() {
                        let r = &recs[idx];
                        let mut has_r = false; let mut plane_r: Vec<u8> = Vec::new();
                        let mut has_g = false; let mut plane_g: Vec<u8> = Vec::new();
                        let mut has_b = false; let mut plane_b: Vec<u8> = Vec::new();
                        let mut has_a = false; let mut plane_a: Vec<u8> = Vec::new();
                        let mut ok_ch = true;
                        let mut ci: usize = 0;
                        while ci < r.ch_ids.len() {
                            let cid = r.ch_ids[ci];
                            let clen = r.ch_lens[ci];
                            let start = lo;
                            if start + clen > data.len() {
                                ok_ch = false;
                                break;
                            }
                            if r.lw > 0 && r.lh > 0 && cid >= -1 && cid <= 2 {
                                match decode_channel_data(data, start, r.lw, r.lh) {
                                    Some((plane, _next)) => {
                                        if cid == 0 { plane_r = plane; has_r = true; }
                                        else if cid == 1 { plane_g = plane; has_g = true; }
                                        else if cid == 2 { plane_b = plane; has_b = true; }
                                        else if cid == -1 { plane_a = plane; has_a = true; }
                                    }
                                    None => {}
                                }
                            }
                            lo = start + clen;
                            ci += 1;
                        }
                        if ok_ch && r.lw > 0 && r.lh > 0 {
                            let mut surf = Surface::blank(r.lw as u32, r.lh as u32);
                            let n = r.lw * r.lh;
                            let mut pi: usize = 0;
                            while pi < n {
                                let o = pi * 4;
                                let rv = if has_r { plane_r[pi] } else { 0 };
                                let gv = if has_g { plane_g[pi] } else { rv };
                                let bv = if has_b { plane_b[pi] } else { rv };
                                let av = if has_a { plane_a[pi] } else { 255 };
                                surf.data[o] = rv;
                                surf.data[o + 1] = gv;
                                surf.data[o + 2] = bv;
                                surf.data[o + 3] = av;
                                pi += 1;
                            }
                            let mut layer = Layer::new_raster((idx + 1) as u32, r.name.as_slice(), 1, 1, Rgba8::transparent());
                            layer.kind = LayerKind::Raster;
                            layer.blend = r.blend;
                            layer.opacity = r.opacity;
                            layer.flags.visible = r.visible;
                            layer.flags.clipped = r.clipped;
                            layer.offset_x = r.left;
                            layer.offset_y = r.top;
                            layer.has_pixels = true;
                            layer.pixels = surf;
                            parsed_layers.push(layer);
                        }
                        idx += 1;
                    }
                }
            }
        }
    }

    if parsed_layers.len() > 0 {
        doc.active_layer = parsed_layers.len() - 1;
        doc.layers = parsed_layers;
        // A record without pixels gives no layer, so the last id can be larger than the count.
        doc.repair_layer_ids();
        return Some(doc);
    }

    // Fallback: decode flattened composite Image Data
    let mut co = lm_end;
    if co + 2 <= data.len() {
        let comp = match read_u16_be(data, co) { Some(v) => v, None => return None };
        co += 2;
        let fw = w as usize;
        let fh = h as usize;
        let total = fw * fh;
        let ch = if doc_channels < 4 { doc_channels } else { 4 };
        let mut planes: Vec<Vec<u8>> = Vec::new();
        if comp == 0 {
            let mut c: usize = 0;
            while c < ch && co + total <= data.len() {
                let mut pl: Vec<u8> = Vec::with_capacity(total);
                let mut k: usize = 0;
                while k < total {
                    pl.push(data[co + k]);
                    k += 1;
                }
                planes.push(pl);
                co += total;
                c += 1;
            }
        } else if comp == 1 {
            let mut all_counts: Vec<usize> = Vec::with_capacity(ch * fh);
            let mut ci: usize = 0;
            while ci < ch * fh {
                match read_u16_be(data, co) {
                    Some(rc) => { all_counts.push(rc as usize); co += 2; }
                    None => break,
                }
                ci += 1;
            }
            let mut c: usize = 0;
            while c < ch {
                let mut pl: Vec<u8> = Vec::with_capacity(total);
                let mut y: usize = 0;
                while y < fh {
                    let slot = c * fh + y;
                    if slot < all_counts.len() {
                        let rlen = all_counts[slot];
                        if co + rlen <= data.len() {
                            let row = packbits_decode(data, co, rlen, fw);
                            pl.extend_from_slice(row.as_slice());
                            co += rlen;
                        }
                    }
                    y += 1;
                }
                while pl.len() < total {
                    pl.push(255);
                }
                planes.push(pl);
                c += 1;
            }
        }
        if planes.len() > 0 {
            let mut surf = Surface::blank(w, h);
            let has_g = planes.len() > 1;
            let has_b = planes.len() > 2;
            let has_a = planes.len() > 3;
            let mut pi: usize = 0;
            while pi < total {
                let o = pi * 4;
                let rv = planes[0][pi];
                surf.data[o] = rv;
                surf.data[o + 1] = if has_g { planes[1][pi] } else { rv };
                surf.data[o + 2] = if has_b { planes[2][pi] } else { rv };
                surf.data[o + 3] = if has_a { planes[3][pi] } else { 255 };
                pi += 1;
            }
            doc.layers[0].pixels = surf;
            return Some(doc);
        }
    }
    None
}
