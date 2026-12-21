//! A small PNG picture of the document, for clients that show or examine the image.
//!
//! The picture has the same pixels as an export. The module makes it smaller with an area
//! filter: each output pixel is the mean of all document pixels that it covers. The mean uses
//! the alpha value as a weight, so transparent pixels do not change the colors.

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use rayon::prelude::*;
use serde_json::{Value, json};

use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// The maximum value for the longest side of a preview.
pub const MAX_SIZE: u32 = 2048;
pub const DEFAULT_SIZE: u32 = 1024;

/// The color behind transparent pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    /// The PNG file keeps the alpha channel.
    Transparent,
    Checker,
    White,
    Black,
}

impl Background {
    pub const NAMES: [&'static str; 4] = ["transparent", "checker", "white", "black"];

    pub fn from_name(name: &str) -> Result<Self, String> {
        match name {
            "transparent" => Ok(Self::Transparent),
            "checker" => Ok(Self::Checker),
            "white" => Ok(Self::White),
            "black" => Ok(Self::Black),
            _ => Err(format!(
                "The background must be one of {}",
                Self::NAMES.join(", ")
            )),
        }
    }

    /// The gray value at one position. The checkerboard is the same as in the application.
    fn value(self, x: usize, y: usize) -> u8 {
        match self {
            Self::Transparent | Self::Black => 0,
            Self::White => 255,
            Self::Checker if (x / 8 + y / 8).is_multiple_of(2) => 204,
            Self::Checker => 153,
        }
    }
}

/// A rectangle in document pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// The longest side of the picture in pixels. A smaller document keeps its size.
    pub max_size: u32,
    /// The part of the document to show. `None` shows the complete document.
    pub region: Option<Region>,
    pub background: Background,
}

pub struct Preview {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub region: Region,
}

impl Preview {
    /// The position of the picture in the document. `scale` changes a length in the document
    /// to a length in the picture.
    pub fn describe(&self, session: &StudioSession) -> Value {
        let r = self.region;
        let scale = f64::from(self.width) / f64::from(r.width);
        json!({
            "width": self.width,
            "height": self.height,
            "scale": (scale * 1e6).round() / 1e6,
            "region": {"x": r.x, "y": r.y, "width": r.width, "height": r.height},
            "document": {"width": session.doc.w, "height": session.doc.h},
        })
    }
}

pub fn render(session: &StudioSession, options: &Options) -> Result<Preview, String> {
    let (doc_w, doc_h) = (session.doc.w, session.doc.h);
    let region = match options.region {
        None => Region {
            x: 0,
            y: 0,
            width: doc_w,
            height: doc_h,
        },
        Some(r) => {
            if r.x >= doc_w || r.y >= doc_h || r.width == 0 || r.height == 0 {
                return Err(format!(
                    "The region is outside the document ({doc_w} x {doc_h} pixels)"
                ));
            }
            Region {
                width: r.width.min(doc_w - r.x),
                height: r.height.min(doc_h - r.y),
                ..r
            }
        }
    };
    if !(1..=MAX_SIZE).contains(&options.max_size) {
        return Err(format!("The maximum size must be between 1 and {MAX_SIZE}"));
    }
    let flat = session.composite_output();
    if flat.w != doc_w || flat.h != doc_h {
        return Err("The flattened image does not have the size of the document".into());
    }
    let (width, height) = fit(region.width, region.height, options.max_size);
    let pixels = shrink(&flat, region, width, height);
    let png = encode(&pixels, width, height, options.background)?;
    Ok(Preview {
        png,
        width,
        height,
        region,
    })
}

/// The largest size with the same proportions in a square of `max` pixels. Never larger than
/// the source.
fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let longest = w.max(h).max(1);
    if longest <= max {
        return (w, h);
    }
    let side = |v: u32| {
        let scaled = (u64::from(v) * u64::from(max) + u64::from(longest) / 2) / u64::from(longest);
        (scaled as u32).clamp(1, max)
    };
    (side(w), side(h))
}

/// The source pixels of one output pixel with their weights: the first pixel, the weight of the
/// first and of the last pixel, and the pixel after the last. All other weights are 1.
#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
    first: f64,
    last: f64,
}

impl Span {
    fn weight(&self, i: usize) -> f64 {
        if i == self.start {
            self.first
        } else if i + 1 == self.end {
            self.last
        } else {
            1.0
        }
    }
}

fn spans(offset: u32, source: u32, target: u32) -> Vec<Span> {
    let (source, target) = (u64::from(source), u64::from(target));
    (0..target)
        .map(|i| {
            // The limits are exact fractions with the denominator `target`.
            let (from, to) = (i * source, (i + 1) * source);
            let (start, end) = (from / target, to.div_ceil(target));
            let part = |n: u64| n as f64 / target as f64;
            let first = part((start + 1) * target - from).min(part(source));
            let last = if end == start + 1 {
                first
            } else {
                part(to - (end - 1) * target)
            };
            let base = offset as usize;
            Span {
                start: base + start as usize,
                end: base + end as usize,
                first,
                last,
            }
        })
        .collect()
}

/// Reduces one region of `src` to RGBA pixels. Each output row is calculated alone, so the
/// result does not depend on the number of threads.
fn shrink(src: &Surface, region: Region, width: u32, height: u32) -> Vec<u8> {
    let (columns, rows) = (
        spans(region.x, region.width, width),
        spans(region.y, region.height, height),
    );
    let stride = src.w as usize * 4;
    let mut out = vec![0u8; width as usize * height as usize * 4];
    if (width, height) == (region.width, region.height) {
        let (left, bytes) = (region.x as usize * 4, width as usize * 4);
        for (row, span) in out.chunks_exact_mut(bytes).zip(&rows) {
            let start = span.start * stride + left;
            row.copy_from_slice(&src.data[start..start + bytes]);
        }
        return out;
    }
    let area = (f64::from(region.width) / f64::from(width))
        * (f64::from(region.height) / f64::from(height));
    out.par_chunks_exact_mut(width as usize * 4)
        .zip(rows.par_iter())
        .for_each(|(row, span)| {
            // Sums of red, green, blue multiplied by alpha, and of alpha.
            let mut sums = vec![[0f64; 4]; columns.len()];
            for y in span.start..span.end {
                let line = &src.data[y * stride..(y + 1) * stride];
                let row_weight = span.weight(y);
                for (sum, column) in sums.iter_mut().zip(&columns) {
                    for x in column.start..column.end {
                        let p = &line[x * 4..x * 4 + 4];
                        let alpha = f64::from(p[3]) * column.weight(x) * row_weight;
                        sum[0] += f64::from(p[0]) * alpha;
                        sum[1] += f64::from(p[1]) * alpha;
                        sum[2] += f64::from(p[2]) * alpha;
                        sum[3] += alpha;
                    }
                }
            }
            for (pixel, sum) in row.chunks_exact_mut(4).zip(&sums) {
                if sum[3] > 0.0 {
                    for c in 0..3 {
                        pixel[c] = (sum[c] / sum[3]).round() as u8;
                    }
                    pixel[3] = (sum[3] / area).round() as u8;
                }
            }
        });
    out
}

/// Writes a PNG file. A background gives a file without an alpha channel.
fn encode(rgba: &[u8], width: u32, height: u32, background: Background) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png, CompressionType::Default, FilterType::Adaptive);
    let result = if background == Background::Transparent {
        encoder.write_image(rgba, width, height, ExtendedColorType::Rgba8)
    } else {
        let mut rgb = vec![0u8; rgba.len() / 4 * 3];
        rgb.par_chunks_exact_mut(3)
            .zip(rgba.par_chunks_exact(4))
            .enumerate()
            .for_each(|(i, (to, from))| {
                let back = u32::from(background.value(i % width as usize, i / width as usize));
                let alpha = u32::from(from[3]);
                for c in 0..3 {
                    to[c] = ((u32::from(from[c]) * alpha + back * (255 - alpha) + 127) / 255) as u8;
                }
            });
        encoder.write_image(&rgb, width, height, ExtendedColorType::Rgb8)
    };
    result.map_err(|e| format!("Cannot encode the preview: {e}"))?;
    Ok(png)
}

/// Encodes bytes in Base64 with the standard alphabet and padding (RFC 4648, section 4).
/// Reads the text of [`base64`]. `None` if the text is not correct.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(digit);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    Some(out)
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let byte = |i: usize| u32::from(group.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            let index = (bits >> (18 - 6 * i)) & 63;
            out.push(if i <= group.len() {
                char::from(ALPHABET[index as usize])
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn session(w: u32, h: u32, f: impl Fn(u32, u32) -> Rgba8) -> StudioSession {
        let mut s = StudioSession::new_blank("test", w, h, Rgba8::transparent());
        for y in 0..h {
            for x in 0..w {
                s.doc.layers[0].pixels.set_pixel(x, y, f(x, y));
            }
        }
        s
    }

    fn options(max_size: u32, background: Background) -> Options {
        Options {
            max_size,
            region: None,
            background,
        }
    }

    fn decode(p: &Preview) -> image::RgbaImage {
        image::load_from_memory(&p.png).unwrap().to_rgba8()
    }

    #[test]
    fn base64_has_the_values_of_rfc_4648() {
        for (text, code) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(text.as_bytes()), code);
        }
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
    }

    #[test]
    fn a_small_document_keeps_its_size_and_its_pixels() {
        let s = session(5, 3, |x, y| {
            Rgba8::new(x as u8 * 40, y as u8 * 90, 7, 255 - x as u8 * 60)
        });
        let p = render(&s, &options(64, Background::Transparent)).unwrap();
        assert_eq!((p.width, p.height), (5, 3));
        let flat = s.composite_output();
        assert_eq!(decode(&p).as_raw(), &flat.data);
    }

    #[test]
    fn the_size_keeps_the_proportions() {
        assert_eq!(fit(1920, 1080, 1024), (1024, 576));
        assert_eq!(fit(1080, 1920, 1024), (576, 1024));
        assert_eq!(fit(100, 50, 1024), (100, 50));
        assert_eq!(fit(16384, 1, 64), (64, 1));
        assert_eq!(fit(16384, 16384, 1), (1, 1));
    }

    #[test]
    fn a_smaller_picture_has_the_mean_of_the_covered_pixels() {
        // 6 x 4 to 3 x 2: each output pixel covers 2 x 2 pixels.
        let s = session(6, 4, |x, y| {
            let v = (x * 10 + y * 40) as u8;
            Rgba8::new(v, 255 - v, 0, 255)
        });
        let out = decode(&render(&s, &options(3, Background::Transparent)).unwrap());
        for (x, y, p) in out.enumerate_pixels() {
            let mean = (x * 2) as f64 * 10.0 + 5.0 + (y * 2) as f64 * 40.0 + 20.0;
            assert_eq!(p.0, [mean as u8, 255 - mean as u8, 0, 255], "{x} {y}");
        }
        // 3 pixels to 2: the middle pixel belongs to both output pixels.
        let line = session(3, 1, |x, _| {
            Rgba8::new([30, 60, 150][x as usize], 0, 0, 255)
        });
        let out = decode(&render(&line, &options(2, Background::Transparent)).unwrap());
        assert_eq!((out.get_pixel(0, 0)[0], out.get_pixel(1, 0)[0]), (40, 120));
    }

    #[test]
    fn transparent_pixels_do_not_change_the_color() {
        let s = session(2, 1, |x, _| {
            if x == 0 {
                Rgba8::new(200, 10, 20, 255)
            } else {
                Rgba8::new(0, 255, 0, 0)
            }
        });
        let out = decode(&render(&s, &options(1, Background::Transparent)).unwrap());
        assert_eq!(out.get_pixel(0, 0).0, [200, 10, 20, 128]);
    }

    #[test]
    fn a_background_replaces_the_transparency() {
        let s = session(20, 20, |_, _| Rgba8::new(255, 0, 0, 0));
        for (background, first, ninth) in [
            (Background::White, 255, 255),
            (Background::Black, 0, 0),
            (Background::Checker, 204, 153),
        ] {
            let p = render(&s, &options(64, background)).unwrap();
            assert_eq!(
                image::load_from_memory(&p.png).unwrap().color(),
                image::ColorType::Rgb8
            );
            let out = decode(&p);
            assert_eq!(out.get_pixel(0, 0).0, [first, first, first, 255]);
            assert_eq!(out.get_pixel(8, 0).0, [ninth, ninth, ninth, 255]);
        }
    }

    #[test]
    fn a_region_shows_a_part_of_the_document() {
        let s = session(40, 30, |x, y| Rgba8::new(x as u8, y as u8, 0, 255));
        let mut o = options(64, Background::Transparent);
        o.region = Some(Region {
            x: 30,
            y: 20,
            width: 500,
            height: 4,
        });
        let p = render(&s, &o).unwrap();
        assert_eq!(
            p.region,
            Region {
                x: 30,
                y: 20,
                width: 10,
                height: 4
            }
        );
        assert_eq!(decode(&p).get_pixel(9, 3).0, [39, 23, 0, 255]);
        assert_eq!(p.describe(&s)["scale"], 1.0);
        for wrong in [
            (40, 0, 1, 1),
            (0, 30, 1, 1),
            (0, 0, 0, 1),
            (u32::MAX, 0, u32::MAX, 1),
        ] {
            let (x, y, width, height) = wrong;
            o.region = Some(Region {
                x,
                y,
                width,
                height,
            });
            assert!(render(&s, &o).is_err(), "{wrong:?}");
        }
        assert!(render(&s, &options(0, Background::White)).is_err());
        assert!(render(&s, &options(MAX_SIZE + 1, Background::White)).is_err());
    }

    #[test]
    fn the_weights_of_all_output_pixels_cover_the_source_once() {
        for (source, target) in [(3u32, 2u32), (1000, 7), (1920, 1024), (17, 17), (5, 1)] {
            let mut sum = vec![0.0; source as usize];
            for span in spans(0, source, target) {
                let total: f64 = (span.start..span.end).map(|i| span.weight(i)).sum();
                assert!((total - f64::from(source) / f64::from(target)).abs() < 1e-9);
                (span.start..span.end).for_each(|i| sum[i] += span.weight(i));
            }
            assert!(
                sum.iter().all(|w| (w - 1.0).abs() < 1e-9),
                "{source} {target} {sum:?}"
            );
        }
    }
}
