//! Clean-room layered Adobe Photoshop PSD (8BPS v1) reader and writer.
//! Follows the public Adobe Photoshop File Formats Specification:
//! - Header (26 bytes): `8BPS`, version 1, channels, height, width, depth, color mode
//! - Color Mode Data section
//! - Image Resources section (preserves DPI resolution `0x03ED`)
//! - Layer and Mask Information section (bounds, channels, blend mode key, opacity,
//!   visibility flags, Pascal name + `luni` Unicode name, Raw / PackBits RLE channels)
//! - Composite Image Data section (planar R/G/B/(A))

use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::raster::Surface;

fn read_u16_be(data: &[u8], off: usize) -> Option<u16> {
    let b = data.get(off..off + 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

fn read_i16_be(data: &[u8], off: usize) -> Option<i16> {
    let b = data.get(off..off + 2)?;
    Some(i16::from_be_bytes([b[0], b[1]]))
}

fn read_u32_be(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_i32_be(data: &[u8], off: usize) -> Option<i32> {
    let b = data.get(off..off + 4)?;
    Some(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn blend_to_psd_key(b: BlendMode) -> [u8; 4] {
    match b {
        BlendMode::PassThrough => *b"pass",
        BlendMode::Normal => *b"norm",
        BlendMode::Dissolve => *b"diss",
        BlendMode::Darken => *b"dark",
        BlendMode::Multiply => *b"mul ",
        BlendMode::ColorBurn | BlendMode::PaintNetColorBurn => *b"idiv",
        BlendMode::LinearBurn => *b"lbrn",
        BlendMode::DarkerColor => *b"dkCl",
        BlendMode::Lighten => *b"lite",
        BlendMode::Screen => *b"scrn",
        BlendMode::ColorDodge | BlendMode::PaintNetColorDodge => *b"div ",
        BlendMode::LinearDodge => *b"lddg",
        BlendMode::LighterColor => *b"lgCl",
        BlendMode::Overlay => *b"over",
        BlendMode::SoftLight => *b"sLit",
        BlendMode::HardLight => *b"hLit",
        BlendMode::VividLight => *b"vLit",
        BlendMode::LinearLight => *b"lLit",
        BlendMode::PinLight => *b"pLit",
        BlendMode::HardMix => *b"hMix",
        BlendMode::Difference => *b"diff",
        BlendMode::Exclusion => *b"smud",
        BlendMode::Subtract => *b"fsub",
        BlendMode::Divide => *b"fdiv",
        BlendMode::Hue => *b"hue ",
        BlendMode::Saturation => *b"sat ",
        BlendMode::Color => *b"colr",
        BlendMode::Luminosity => *b"lum ",
        _ => *b"norm",
    }
}

fn psd_key_to_blend(key: &[u8]) -> BlendMode {
    match key {
        b"pass" => BlendMode::PassThrough,
        b"norm" => BlendMode::Normal,
        b"diss" => BlendMode::Dissolve,
        b"dark" => BlendMode::Darken,
        b"mul " => BlendMode::Multiply,
        b"idiv" => BlendMode::ColorBurn,
        b"lbrn" => BlendMode::LinearBurn,
        b"dkCl" => BlendMode::DarkerColor,
        b"lite" => BlendMode::Lighten,
        b"scrn" => BlendMode::Screen,
        b"div " => BlendMode::ColorDodge,
        b"lddg" => BlendMode::LinearDodge,
        b"lgCl" => BlendMode::LighterColor,
        b"over" => BlendMode::Overlay,
        b"sLit" => BlendMode::SoftLight,
        b"hLit" => BlendMode::HardLight,
        b"vLit" => BlendMode::VividLight,
        b"lLit" => BlendMode::LinearLight,
        b"pLit" => BlendMode::PinLight,
        b"hMix" => BlendMode::HardMix,
        b"diff" => BlendMode::Difference,
        b"smud" => BlendMode::Exclusion,
        b"fsub" => BlendMode::Subtract,
        b"fdiv" => BlendMode::Divide,
        b"hue " => BlendMode::Hue,
        b"sat " => BlendMode::Saturation,
        b"colr" => BlendMode::Color,
        b"lum " => BlendMode::Luminosity,
        _ => BlendMode::Normal,
    }
}

fn packbits_encode_row(row: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < row.len() {
        // Run detection
        let mut run = 1;
        while i + run < row.len() && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run) as u8);
            out.push(row[i]);
            i += run;
        } else {
            let start = i;
            i += 1;
            while i < row.len() && i - start < 128 {
                if i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2] {
                    break;
                }
                i += 1;
            }
            let lit = i - start;
            out.push((lit - 1) as u8);
            out.extend_from_slice(&row[start..i]);
        }
    }
}

fn packbits_decode(src: &[u8], expected_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0;
    while i < src.len() && out.len() < expected_len {
        let header = src[i] as i8;
        i += 1;
        if header >= 0 {
            let count = (header as usize) + 1;
            let end = (i + count).min(src.len());
            for &b in &src[i..end] {
                if out.len() >= expected_len {
                    break;
                }
                out.push(b);
            }
            i = end;
        } else if header != -128 {
            let count = (1 - (header as i32)) as usize;
            if i >= src.len() {
                break;
            }
            let val = src[i];
            i += 1;
            for _ in 0..count {
                if out.len() >= expected_len {
                    break;
                }
                out.push(val);
            }
        }
    }
    out.resize(expected_len, 0);
    out
}

fn encode_plane_rle(plane: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut counts = Vec::with_capacity(h * 2);
    let mut body = Vec::new();
    for y in 0..h {
        let before = body.len();
        packbits_encode_row(&plane[y * w..(y + 1) * w], &mut body);
        let row_len = (body.len() - before) as u16;
        counts.extend_from_slice(&row_len.to_be_bytes());
    }
    let mut out = Vec::with_capacity(2 + counts.len() + body.len());
    out.extend_from_slice(&1u16.to_be_bytes()); // compression = RLE
    out.extend_from_slice(&counts);
    out.extend_from_slice(&body);
    out
}

fn decode_channel_data(data: &[u8], off: &mut usize, w: usize, h: usize) -> Result<Vec<u8>, String> {
    let comp = read_u16_be(data, *off).ok_or("PSD truncated channel compression")?;
    *off += 2;
    let total = w.checked_mul(h).ok_or("PSD dimension overflow")?;
    match comp {
        0 => {
            let end = off.checked_add(total).ok_or("PSD overflow")?;
            let raw = data.get(*off..end).ok_or("PSD truncated raw channel")?;
            *off = end;
            Ok(raw.to_vec())
        }
        1 => {
            let mut row_lens = Vec::with_capacity(h);
            for _ in 0..h {
                row_lens.push(read_u16_be(data, *off).ok_or("PSD truncated RLE byte count")? as usize);
                *off += 2;
            }
            let mut out = Vec::with_capacity(total);
            for rlen in row_lens {
                let end = off.checked_add(rlen).ok_or("PSD overflow")?;
                let slice = data.get(*off..end).ok_or("PSD truncated RLE row")?;
                *off = end;
                let row = packbits_decode(slice, w);
                out.extend_from_slice(&row);
            }
            Ok(out)
        }
        other => Err(format!("Unsupported PSD compression mode: {other}")),
    }
}

/// Encodes a layered `Document` as a real Adobe Photoshop `.psd` file (`8BPS` v1, RLE compressed).
pub fn encode_psd(doc: &Document) -> Vec<u8> {
    let flat = composite_document(doc);
    let w = doc.w;
    let h = doc.h;
    let mut out = Vec::new();

    // 1. Header (26 bytes)
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes()); // version 1 = PSD
    out.extend_from_slice(&[0u8; 6]); // reserved
    out.extend_from_slice(&4u16.to_be_bytes()); // 4 channels: RGBA
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes()); // 8 bits/channel
    out.extend_from_slice(&3u16.to_be_bytes()); // RGB mode

    // 2. Color Mode Data (empty for RGB)
    out.extend_from_slice(&0u32.to_be_bytes());

    // 3. Image Resources (ResolutionInfo 0x03ED)
    let mut res_block = Vec::new();
    let dpi_fixed = doc.ppi.max(72) << 16;
    res_block.extend_from_slice(b"8BIM");
    res_block.extend_from_slice(&0x03EDu16.to_be_bytes());
    res_block.extend_from_slice(&[0u8, 0u8]); // empty Pascal name (padded to even)
    res_block.extend_from_slice(&16u32.to_be_bytes());
    res_block.extend_from_slice(&dpi_fixed.to_be_bytes());
    res_block.extend_from_slice(&1u16.to_be_bytes());
    res_block.extend_from_slice(&1u16.to_be_bytes());
    res_block.extend_from_slice(&dpi_fixed.to_be_bytes());
    res_block.extend_from_slice(&1u16.to_be_bytes());
    res_block.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(res_block.len() as u32).to_be_bytes());
    out.extend_from_slice(&res_block);

    // 4. Layer and Mask Information
    let mut layer_records = Vec::new();
    let mut layer_channels_blob = Vec::new();
    let raster_layers: Vec<&Layer> = doc.layers.iter().filter(|l| l.has_pixels && l.pixels.w > 0 && l.pixels.h > 0).collect();

    for l in &raster_layers {
        let lw = l.pixels.w as usize;
        let lh = l.pixels.h as usize;
        let mut ch_r = Vec::with_capacity(lw * lh);
        let mut ch_g = Vec::with_capacity(lw * lh);
        let mut ch_b = Vec::with_capacity(lw * lh);
        let mut ch_a = Vec::with_capacity(lw * lh);
        for px in l.pixels.data.chunks_exact(4) {
            ch_r.push(px[0]);
            ch_g.push(px[1]);
            ch_b.push(px[2]);
            ch_a.push(px[3]);
        }
        let enc_a = encode_plane_rle(&ch_a, lw, lh);
        let enc_r = encode_plane_rle(&ch_r, lw, lh);
        let enc_g = encode_plane_rle(&ch_g, lw, lh);
        let enc_b = encode_plane_rle(&ch_b, lw, lh);

        let top = l.offset_y;
        let left = l.offset_x;
        let bottom = top + l.pixels.h as i32;
        let right = left + l.pixels.w as i32;
        layer_records.extend_from_slice(&top.to_be_bytes());
        layer_records.extend_from_slice(&left.to_be_bytes());
        layer_records.extend_from_slice(&bottom.to_be_bytes());
        layer_records.extend_from_slice(&right.to_be_bytes());
        layer_records.extend_from_slice(&4u16.to_be_bytes()); // channel count

        // Channel IDs: -1 (alpha), 0 (R), 1 (G), 2 (B)
        for (id, enc) in [(-1i16, &enc_a), (0i16, &enc_r), (1i16, &enc_g), (2i16, &enc_b)] {
            layer_records.extend_from_slice(&id.to_be_bytes());
            layer_records.extend_from_slice(&(enc.len() as u32).to_be_bytes());
            layer_channels_blob.extend_from_slice(enc);
        }

        layer_records.extend_from_slice(b"8BIM");
        layer_records.extend_from_slice(&blend_to_psd_key(l.blend));
        layer_records.push(l.opacity);
        layer_records.push(if l.flags.clipped { 1 } else { 0 });
        let mut flags = 0u8;
        if !l.flags.visible {
            flags |= 0x02;
        }
        layer_records.push(flags);
        layer_records.push(0u8); // filler

        // Extra data field: mask(4=0) + blending ranges(4=0) + Pascal name padded to 4 + luni
        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes()); // mask data len
        extra.extend_from_slice(&0u32.to_be_bytes()); // blending ranges len
        let name_str = String::from_utf8_lossy(&l.name);
        let name_bytes = name_str.as_bytes();
        let nlen = name_bytes.len().min(255);
        extra.push(nlen as u8);
        extra.extend_from_slice(&name_bytes[..nlen]);
        while (1 + nlen + (extra.len() - 8 - 1 - nlen)) % 4 != 0 {
            extra.push(0);
        }
        // Unicode layer name tagged block (`luni`)
        let utf16: Vec<u16> = name_str.encode_utf16().collect();
        let luni_len = 4 + utf16.len() * 2;
        let luni_pad = if luni_len % 2 == 1 { 1 } else { 0 };
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(b"luni");
        extra.extend_from_slice(&((luni_len + luni_pad) as u32).to_be_bytes());
        extra.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
        for u in utf16 {
            extra.extend_from_slice(&u.to_be_bytes());
        }
        for _ in 0..luni_pad {
            extra.push(0);
        }
        layer_records.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        layer_records.extend_from_slice(&extra);
    }

    let mut layer_info = Vec::new();
    layer_info.extend_from_slice(&(-(raster_layers.len() as i16)).to_be_bytes());
    layer_info.extend_from_slice(&layer_records);
    layer_info.extend_from_slice(&layer_channels_blob);
    if layer_info.len() % 2 == 1 {
        layer_info.push(0);
    }

    let mut lm_section = Vec::new();
    lm_section.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
    lm_section.extend_from_slice(&layer_info);
    lm_section.extend_from_slice(&0u32.to_be_bytes()); // global layer mask info len
    out.extend_from_slice(&(lm_section.len() as u32).to_be_bytes());
    out.extend_from_slice(&lm_section);

    // 5. Composite Merged Image Data (RLE PackBits, planar R, G, B, A)
    let fw = flat.w as usize;
    let fh = flat.h as usize;
    let mut pr = Vec::with_capacity(fw * fh);
    let mut pg = Vec::with_capacity(fw * fh);
    let mut pb = Vec::with_capacity(fw * fh);
    let mut pa = Vec::with_capacity(fw * fh);
    for px in flat.data.chunks_exact(4) {
        pr.push(px[0]);
        pg.push(px[1]);
        pb.push(px[2]);
        pa.push(px[3]);
    }
    out.extend_from_slice(&1u16.to_be_bytes()); // RLE
    let mut row_counts = Vec::with_capacity(4 * fh * 2);
    let mut rle_body = Vec::new();
    for plane in [&pr, &pg, &pb, &pa] {
        for y in 0..fh {
            let start = rle_body.len();
            packbits_encode_row(&plane[y * fw..(y + 1) * fw], &mut rle_body);
            row_counts.extend_from_slice(&((rle_body.len() - start) as u16).to_be_bytes());
        }
    }
    out.extend_from_slice(&row_counts);
    out.extend_from_slice(&rle_body);
    out
}

/// Decodes a layered Adobe Photoshop `.psd` file (`8BPS` v1) into a `Document`.
pub fn decode_psd(data: &[u8]) -> Result<Document, String> {
    if data.len() < 26 || &data[0..4] != b"8BPS" {
        return Err("Not a valid PSD file (missing 8BPS header)".into());
    }
    let ver = read_u16_be(data, 4).ok_or("Missing PSD version")?;
    if ver != 1 {
        return Err(format!("Unsupported PSD version {ver} (expected 1)"));
    }
    let doc_channels = read_u16_be(data, 12).ok_or("Missing channel count")? as usize;
    let h = read_u32_be(data, 14).ok_or("Missing PSD height")?;
    let w = read_u32_be(data, 18).ok_or("Missing PSD width")?;
    let depth = read_u16_be(data, 22).ok_or("Missing PSD depth")?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("Invalid PSD dimensions: {w}x{h}"));
    }
    if depth != 8 {
        return Err(format!("Unsupported PSD depth {depth} (expected 8-bit)"));
    }

    let mut off = 26usize;
    let cm_len = read_u32_be(data, off).ok_or("Missing color mode length")? as usize;
    off = off.checked_add(4 + cm_len).ok_or("PSD color mode overflow")?;
    let ir_len = read_u32_be(data, off).ok_or("Missing image resources length")? as usize;
    off = off.checked_add(4 + ir_len).ok_or("PSD image resources overflow")?;

    let lm_len = read_u32_be(data, off).ok_or("Missing layer & mask length")? as usize;
    off += 4;
    let lm_end = off.checked_add(lm_len).ok_or("PSD layer section overflow")?;

    let mut doc = Document::new(w, h, Rgba8::transparent());
    let mut parsed_layers = Vec::new();

    if lm_len >= 4 {
        let li_len = read_u32_be(data, off).ok_or("Missing layer info len")? as usize;
        let mut lo = off + 4;
        if li_len >= 2 && lo + li_len <= data.len() {
            let raw_count = read_i16_be(data, lo).ok_or("Missing layer count")?;
            lo += 2;
            let count = raw_count.unsigned_abs() as usize;
            if count > 0 && count <= 512 {
                struct Rec {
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
                let mut recs = Vec::with_capacity(count);
                let mut ok_meta = true;
                for _ in 0..count {
                    if lo + 18 > data.len() {
                        ok_meta = false;
                        break;
                    }
                    let top = read_i32_be(data, lo).unwrap();
                    let left = read_i32_be(data, lo + 4).unwrap();
                    let bottom = read_i32_be(data, lo + 8).unwrap();
                    let right = read_i32_be(data, lo + 12).unwrap();
                    let ch_cnt = read_u16_be(data, lo + 16).unwrap() as usize;
                    lo += 18;
                    let mut ch_ids = Vec::with_capacity(ch_cnt);
                    let mut ch_lens = Vec::with_capacity(ch_cnt);
                    for _ in 0..ch_cnt {
                        if lo + 6 > data.len() {
                            ok_meta = false;
                            break;
                        }
                        ch_ids.push(read_i16_be(data, lo).unwrap());
                        ch_lens.push(read_u32_be(data, lo + 2).unwrap() as usize);
                        lo += 6;
                    }
                    if !ok_meta || lo + 16 > data.len() {
                        ok_meta = false;
                        break;
                    }
                    let blend = psd_key_to_blend(&data[lo + 4..lo + 8]);
                    let opacity = data[lo + 8];
                    let clipped = data[lo + 9] != 0;
                    let flags = data[lo + 10];
                    let visible = (flags & 0x02) == 0;
                    let extra_len = read_u32_be(data, lo + 12).unwrap() as usize;
                    lo += 16;
                    let extra_end = lo + extra_len;
                    if extra_end > data.len() {
                        ok_meta = false;
                        break;
                    }
                    let mut eo = lo;
                    let mut name = b"Layer".to_vec();
                    if eo + 4 <= extra_end {
                        let mlen = read_u32_be(data, eo).unwrap() as usize;
                        eo += 4 + mlen;
                    }
                    if eo + 4 <= extra_end {
                        let blen = read_u32_be(data, eo).unwrap() as usize;
                        eo += 4 + blen;
                    }
                    if eo < extra_end {
                        let nlen = data[eo] as usize;
                        if eo + 1 + nlen <= extra_end && nlen > 0 {
                            name = data[eo + 1..eo + 1 + nlen].to_vec();
                        }
                    }
                    lo = extra_end;
                    let lw = (right - left).max(0) as usize;
                    let lh = (bottom - top).max(0) as usize;
                    recs.push(Rec { top, left, lw, lh, ch_ids, ch_lens, blend, opacity, clipped, visible, name });
                }
                if ok_meta {
                    for (idx, r) in recs.into_iter().enumerate() {
                        let mut planes: Vec<(i16, Vec<u8>)> = Vec::new();
                        let mut ok_ch = true;
                        for (cid, clen) in r.ch_ids.into_iter().zip(r.ch_lens.into_iter()) {
                            let start = lo;
                            if start + clen > data.len() {
                                ok_ch = false;
                                break;
                            }
                            if r.lw > 0 && r.lh > 0 && (-1..=2).contains(&cid) {
                                let mut co = start;
                                if let Ok(p) = decode_channel_data(data, &mut co, r.lw, r.lh) {
                                    planes.push((cid, p));
                                }
                            }
                            lo = start + clen;
                        }
                        if !ok_ch || r.lw == 0 || r.lh == 0 {
                            continue;
                        }
                        let mut surf = Surface::blank(r.lw as u32, r.lh as u32);
                        let get_p = |id: i16| planes.iter().find(|(k, _)| *k == id).map(|(_, v)| v.as_slice());
                        let pr = get_p(0);
                        let pg = get_p(1).or(pr);
                        let pb = get_p(2).or(pr);
                        let pa = get_p(-1);
                        let n = r.lw * r.lh;
                        for i in 0..n {
                            let o = i * 4;
                            surf.data[o] = pr.map_or(0, |p| p[i]);
                            surf.data[o + 1] = pg.map_or(0, |p| p[i]);
                            surf.data[o + 2] = pb.map_or(0, |p| p[i]);
                            surf.data[o + 3] = pa.map_or(255, |p| p[i]);
                        }
                        let mut layer = Layer::new_raster((idx + 1) as u32, &r.name, 1, 1, Rgba8::transparent());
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
                }
            }
        }
    }

    if !parsed_layers.is_empty() {
        doc.next_layer_id = parsed_layers.len() as u32 + 1;
        doc.active_layer = parsed_layers.len() - 1;
        doc.layers = parsed_layers;
        return Ok(doc);
    }

    // Fallback: decode flattened composite Image Data
    let mut co = lm_end;
    if co + 2 <= data.len() {
        let comp = read_u16_be(data, co).unwrap();
        co += 2;
        let fw = w as usize;
        let fh = h as usize;
        let total = fw * fh;
        let mut planes = Vec::new();
        if comp == 0 {
            for _ in 0..doc_channels.min(4) {
                if co + total > data.len() {
                    break;
                }
                planes.push(data[co..co + total].to_vec());
                co += total;
            }
        } else if comp == 1 {
            let ch = doc_channels.min(4);
            let mut all_counts = Vec::with_capacity(ch * fh);
            for _ in 0..(ch * fh) {
                if let Some(rc) = read_u16_be(data, co) {
                    all_counts.push(rc as usize);
                    co += 2;
                }
            }
            for c in 0..ch {
                let mut plane = Vec::with_capacity(total);
                for y in 0..fh {
                    if let Some(&rlen) = all_counts.get(c * fh + y) {
                        if co + rlen <= data.len() {
                            plane.extend_from_slice(&packbits_decode(&data[co..co + rlen], fw));
                            co += rlen;
                        }
                    }
                }
                plane.resize(total, 255);
                planes.push(plane);
            }
        }
        if !planes.is_empty() {
            let mut surf = Surface::blank(w, h);
            let pr = &planes[0];
            let pg = planes.get(1).unwrap_or(pr);
            let pb = planes.get(2).unwrap_or(pr);
            let pa = planes.get(3);
            for i in 0..total {
                let o = i * 4;
                surf.data[o] = pr[i];
                surf.data[o + 1] = pg[i];
                surf.data[o + 2] = pb[i];
                surf.data[o + 3] = pa.map_or(255, |p| p[i]);
            }
            doc.layers[0].pixels = surf;
            return Ok(doc);
        }
    }

    Err("PSD contained neither readable layers nor composite image data".into())
}
