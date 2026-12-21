//! A GIF writer for one picture with a palette.

use super::bytes::Put;

/// Writes a GIF file. `palette` has 1 to 256 colors, and `index` has one entry for each pixel.
pub fn encode(w: u32, h: u32, palette: &[[u8; 3]], transparent: Option<u8>, index: &[u8]) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || w > 65_535 || h > 65_535 {
        return Err(format!("A GIF file cannot hold {w} × {h} pixels"));
    }
    if palette.is_empty() || palette.len() > 256 || index.len() != w as usize * h as usize {
        return Err("The GIF palette is not valid".into());
    }
    let bits = (usize::BITS - (palette.len() - 1).leading_zeros()).clamp(1, 8);
    let mut out = b"GIF89a".to_vec();
    out.u16le(w as u16);
    out.u16le(h as u16);
    out.extend_from_slice(&[0x80 | 7 << 4 | (bits as u8 - 1), transparent.unwrap_or(0), 0]);
    for i in 0..1usize << bits {
        out.extend_from_slice(palette.get(i).unwrap_or(&[0; 3]));
    }
    if let Some(t) = transparent {
        out.extend_from_slice(&[0x21, 0xF9, 4, 1, 0, 0, t, 0]);
    }
    out.push(0x2C);
    [0, 0, w as u16, h as u16].iter().for_each(|v| out.u16le(*v));
    out.push(0);
    let min = bits.max(2);
    out.push(min as u8);
    for block in lzw(index, min).chunks(255) {
        out.push(block.len() as u8);
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&[0, 0x3B]);
    Ok(out)
}

fn lzw(index: &[u8], min: u32) -> Vec<u8> {
    const EMPTY: u16 = u16::MAX;
    let (clear, end) = (1u16 << min, (1u16 << min) + 1);
    let mut out = Vec::new();
    let (mut acc, mut have) = (0u32, 0u32);
    let mut put = |code: u16, size: u32, out: &mut Vec<u8>| {
        acc |= (code as u32) << have;
        have += size;
        while have >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            have -= 8;
        }
    };
    // For each code and each next color: the code of the longer text.
    let mut table = vec![EMPTY; 4096 * 256];
    let (mut next, mut size) = (end + 1, min + 1);
    put(clear, size, &mut out);
    let mut colors = index.iter().copied();
    let mut code = u16::from(colors.next().unwrap_or(0));
    for c in colors {
        let at = code as usize * 256 + c as usize;
        if table[at] != EMPTY {
            code = table[at];
            continue;
        }
        put(code, size, &mut out);
        if next < 4096 {
            table[at] = next;
            if u32::from(next) == 1 << size {
                size += 1;
            }
            next += 1;
        } else {
            put(clear, size, &mut out);
            table.fill(EMPTY);
            next = end + 1;
            size = min + 1;
        }
        code = u16::from(c);
    }
    put(code, size, &mut out);
    // A reader adds one more code after the last one, and the size of the next code follows.
    if next < 4096 && u32::from(next) == 1 << size {
        size += 1;
    }
    put(end, size, &mut out);
    put(0, 7, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_decoder_reads_the_same_pixels() {
        for (w, h, n) in [(1u32, 1u32, 1usize), (3, 2, 2), (40, 30, 5), (257, 131, 256), (300, 300, 17), (640, 480, 256)] {
            let palette: Vec<[u8; 3]> = (0..n).map(|i| [i as u8, (i * 7) as u8, (i * 31) as u8]).collect();
            let mut x = 7u32;
            let index: Vec<u8> = (0..w * h)
                .map(|i| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    // Half of the picture is noise, and the other half has long runs.
                    let v = if i < w * h / 2 { x >> 16 } else { i / 97 };
                    (v % n as u32) as u8
                })
                .collect();
            let bytes = encode(w, h, &palette, (n > 2).then_some(1), &index).unwrap();
            let got = image::load_from_memory_with_format(&bytes, image::ImageFormat::Gif).unwrap().to_rgba8();
            assert_eq!(got.dimensions(), (w, h));
            for (p, i) in got.pixels().zip(&index) {
                if n > 2 && *i == 1 {
                    assert_eq!(p.0[3], 0);
                } else {
                    assert_eq!(p.0[..3], palette[*i as usize]);
                }
            }
        }
        assert!(encode(0, 1, &[[0; 3]], None, &[]).is_err());
        assert!(encode(70_000, 1, &[[0; 3]], None, &vec![0; 70_000]).is_err());
    }
}
