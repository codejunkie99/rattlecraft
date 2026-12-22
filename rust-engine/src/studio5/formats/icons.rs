//! Icons with more than one size: ICO and CUR of Windows, and ICNS of macOS.

use super::bytes::Reader;
use super::pictures::{MAX_BYTES, size, surface};
use super::png;
use crate::rt_core::raster::Surface;

type Pictures = Vec<(String, Surface)>;

/// Adds a picture and checks the sum of all sizes.
fn add(list: &mut Pictures, s: Surface) -> Result<(), String> {
    let used: u64 = list.iter().map(|p| p.1.data.len() as u64).sum();
    if used + s.data.len() as u64 > MAX_BYTES {
        return Err(format!("The pictures of the icon need more than {} MB", MAX_BYTES >> 20));
    }
    list.push((format!("{} x {}", s.w, s.h), s));
    Ok(())
}

/// The smallest picture first. With equal sizes the order of the file stays.
fn sorted(mut list: Pictures) -> Result<Pictures, String> {
    if list.is_empty() {
        return Err("The icon has no picture that this program can read".into());
    }
    list.sort_by_key(|p| p.1.w as u64 * p.1.h as u64);
    Ok(list)
}

fn read_png(b: &[u8]) -> Result<Surface, String> {
    let (w, h) = png::dimensions(b).ok_or("The icon has a damaged PNG picture")?;
    size(w, h)?;
    png::decode(b).map(|d| d.surface)
}

/// Reads all pictures of an ICO or CUR file.
pub fn read_ico(b: &[u8]) -> Result<Pictures, String> {
    let mut r = Reader::new(b, "ICO");
    r.skip(4)?;
    let count = r.u16le()? as usize;
    r.fits(count, 16)?;
    let mut out = Vec::new();
    for _ in 0..count {
        r.skip(8)?;
        let (len, at) = (r.u32le()? as usize, r.u32le()? as usize);
        let data = b.get(at..at.saturating_add(len)).ok_or_else(|| r.damaged())?;
        let s = if data.starts_with(b"\x89PNG") { read_png(data)? } else { bitmap(data)? };
        add(&mut out, s)?;
    }
    sorted(out)
}

/// A Windows bitmap without the file header. Its height counts the colors and the mask.
fn bitmap(b: &[u8]) -> Result<Surface, String> {
    let mut r = Reader::new(b, "ICO");
    let head = r.u32le()? as usize;
    let (w, h) = (r.i32le()?, r.i32le()?);
    let (w, h) = size(u32::try_from(w).map_err(|_| r.damaged())?, u32::try_from(h).map_err(|_| r.damaged())? / 2)?;
    r.skip(2)?;
    let bits = r.u16le()? as usize;
    let packing = r.u32le()?;
    if !matches!(bits, 1 | 4 | 8 | 24 | 32) || packing != 0 {
        return Err(format!("An icon with {bits} bits and the compression {packing} is not supported"));
    }
    r.skip(12)?;
    let used = r.u32le()? as usize;
    r.seek(head)?;
    let colors = match bits {
        24 | 32 => 0,
        _ if used == 0 => 1 << bits,
        _ => used.min(1 << bits),
    };
    let table = r.take(colors * 4)?;
    let (line, mask_line) = ((w * bits).div_ceil(32) * 4, w.div_ceil(32) * 4);
    let data = r.take(line * h)?;
    // Some files with an alpha channel have no mask.
    let mask = r.take(mask_line * h).ok();
    let alpha = bits == 32 && data.chunks_exact(4).any(|p| p[3] != 0);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in (0..h).rev() {
        let row = &data[y * line..][..line];
        for x in 0..w {
            let c = match bits {
                24 | 32 => row.get(x * bits / 8..x * bits / 8 + 3),
                _ => {
                    let n = row[x * bits / 8] as usize >> (8 - bits - x * bits % 8) & ((1 << bits) - 1);
                    table.get(n * 4..n * 4 + 3)
                }
            };
            let c = c.unwrap_or(&[0; 3]);
            let hidden = mask.is_some_and(|m| m[y * mask_line + x / 8] >> (7 - x % 8) & 1 == 1);
            let a = if alpha {
                row[x * 4 + 3]
            } else if hidden {
                0
            } else {
                255
            };
            out.extend([c[2], c[1], c[0], a]);
        }
    }
    Ok(surface(w, h, out))
}

/// One color channel of an old ICNS picture. Returns `None` for damaged data.
fn runs(b: &mut &[u8], n: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let (&c, rest) = b.split_first()?;
        if c >= 128 {
            let (&v, rest) = rest.split_first()?;
            out.resize(out.len() + c as usize - 125, v);
            *b = rest;
        } else {
            out.extend(rest.get(..c as usize + 1)?);
            *b = &rest[c as usize + 1..];
        }
    }
    (out.len() == n).then_some(out)
}

/// Reads the pictures of an ICNS file. Pictures in JPEG 2000 are skipped.
pub fn read_icns(b: &[u8]) -> Result<Pictures, String> {
    let mut r = Reader::new(b, "ICNS");
    if r.take(4)? != b"icns" {
        return Err("The file is not an ICNS file".into());
    }
    let total = r.u32be()? as usize;
    if total > b.len() || total < 8 {
        return Err(r.damaged());
    }
    let mut parts: Vec<(&[u8], &[u8])> = Vec::new();
    while r.pos() + 8 <= total {
        let kind = r.take(4)?;
        let n = (r.u32be()? as usize).checked_sub(8).ok_or_else(|| r.damaged())?;
        parts.push((kind, r.take(n)?));
    }
    let mut out = Vec::new();
    for (kind, data) in &parts {
        if data.starts_with(b"\x89PNG") {
            add(&mut out, read_png(data)?)?;
            continue;
        }
        let (side, mask): (usize, &[u8]) = match *kind {
            b"is32" => (16, b"s8mk"),
            b"il32" => (32, b"l8mk"),
            b"ih32" => (48, b"h8mk"),
            b"it32" => (128, b"t8mk"),
            b"ic04" if data.starts_with(b"ARGB") => (16, b""),
            b"ic05" if data.starts_with(b"ARGB") => (32, b""),
            _ => continue,
        };
        let n = side * side;
        let damaged = || r.damaged();
        // The largest old picture starts with four zero bytes, and the new ones with a name.
        let mut rest = if side == 128 || mask.is_empty() { data.get(4..).ok_or_else(damaged)? } else { *data };
        let alpha = if mask.is_empty() {
            runs(&mut rest, n).ok_or_else(damaged)?
        } else {
            parts.iter().find(|p| p.0 == mask && p.1.len() >= n).map_or_else(|| vec![255; n], |p| p.1[..n].to_vec())
        };
        let mut channel = || runs(&mut rest, n).ok_or_else(damaged);
        let (red, green, blue) = (channel()?, channel()?, channel()?);
        let data = (0..n).flat_map(|i| [red[i], green[i], blue[i], alpha[i]]).collect();
        add(&mut out, surface(side, side, data))?;
    }
    sorted(out)
}

#[cfg(test)]
mod tests {
    use super::super::assets::write_ico;
    use super::super::bytes::Put;
    use super::super::png::Effort;
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn picture(side: u32) -> Vec<u8> {
        png::encode_surface(&Surface::new(side, side, Rgba8::new(side as u8, 2, 3, 128)), Effort::Fast, Vec::new()).unwrap()
    }

    /// A 2x2 bitmap with 24 bits. The first pixel of the lower row is hidden.
    fn small_bitmap() -> Vec<u8> {
        let mut f = Vec::new();
        [40u32, 2, 4].into_iter().for_each(|v| f.u32le(v));
        f.extend([1, 0, 24, 0]);
        f.resize(40, 0);
        f.extend([1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0]);
        f.extend([0x80, 0, 0, 0, 0, 0, 0, 0]);
        f
    }

    #[test]
    fn an_ico_file_gives_all_sizes() {
        let f = write_ico(&[(32, picture(32)), (2, small_bitmap()), (16, picture(16))]);
        let list = read_ico(&f).unwrap();
        assert_eq!(list.iter().map(|p| p.1.w).collect::<Vec<_>>(), [2, 16, 32]);
        assert_eq!(list[0].1.data, [9, 8, 7, 255, 12, 11, 10, 255, 3, 2, 1, 0, 6, 5, 4, 255]);
        assert_eq!(list[2].1.data[..4], [32, 2, 3, 128]);
        for n in 0..f.len() {
            assert!(read_ico(&f[..n]).is_err(), "{n}");
        }
    }

    #[test]
    fn a_saved_icon_has_the_sizes_up_to_the_document() {
        let s = crate::session::StudioSession::new_blank("t", 50, 40, Rgba8::new(200, 100, 50, 255));
        let list = read_ico(&super::super::assets::encode_ico(&s).unwrap()).unwrap();
        assert_eq!(list.iter().map(|p| p.1.w).collect::<Vec<_>>(), [16, 24, 32, 48]);
        // The document is wide, so the first row of an icon is transparent.
        assert_eq!((list[3].1.get_pixel(0, 0).a, list[3].1.get_pixel(24, 24)), (0, Rgba8::new(200, 100, 50, 255)));
    }

    #[test]
    fn an_icns_file_gives_png_and_old_pictures() {
        let mut old = Vec::new();
        for v in [10, 20, 30] {
            // 256 = 130 + 126
            old.extend([255, v, 251, v]);
        }
        let blocks = [(b"is32", old), (b"s8mk", vec![77; 256]), (b"ic07", picture(8))];
        let mut f = b"icns".to_vec();
        f.u32be(8 + blocks.iter().map(|b| b.1.len() as u32 + 8).sum::<u32>());
        for (kind, data) in &blocks {
            f.extend(*kind);
            f.u32be(data.len() as u32 + 8);
            f.extend(data);
        }
        let list = read_icns(&f).unwrap();
        assert_eq!((list[0].1.w, list[1].1.w), (8, 16));
        assert_eq!(list[1].1.data[1020..], [10, 20, 30, 77]);
        for n in 0..f.len() {
            assert!(read_icns(&f[..n]).is_err(), "{n}");
        }
    }
}
