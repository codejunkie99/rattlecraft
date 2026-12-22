//! Bitmap tips with reduced copies, and gray patterns for textures.

use std::io::{Read, Write};
use std::sync::OnceLock;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::util::{base64_decode, base64_encode};

/// Longest side of a tip image or a pattern.
pub const MAX_SIDE: u32 = 8192;

/// One resolution of a tip image. A border of one zero pixel around the image makes the
/// interpolation simple and gives smooth edges.
#[derive(Debug)]
pub struct Level {
    pub w: usize,
    pub h: usize,
    stride: usize,
    data: Vec<u16>,
}

impl Level {
    /// Bilinear value at a position in pixels of this level, 0 to 1. Outside the image the
    /// value is 0.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        // The border shifts the pixel centres from 0.5 to 1.5.
        let (x, y) = (x + 0.5, y + 0.5);
        if !(x >= 0.0 && y >= 0.0) {
            return 0.0;
        }
        let (xi, yi) = (x as usize, y as usize);
        if xi > self.w || yi > self.h {
            return 0.0;
        }
        let (fx, fy) = (x - xi as f32, y - yi as f32);
        let i = yi * self.stride + xi;
        let (Some(a), Some(b)) = (self.data.get(i..i + 2), self.data.get(i + self.stride..i + self.stride + 2)) else {
            return 0.0;
        };
        let top = a[0] as f32 + (a[1] as f32 - a[0] as f32) * fx;
        let bottom = b[0] as f32 + (b[1] as f32 - b[0] as f32) * fx;
        (top + (bottom - top) * fy) * (1.0 / 65535.0)
    }

    fn get(&self, x: usize, y: usize) -> u32 {
        if x < self.w && y < self.h { self.data[(y + 1) * self.stride + x + 1] as u32 } else { 0 }
    }

    fn from_fn(w: usize, h: usize, mut f: impl FnMut(usize, usize) -> u16) -> Self {
        let stride = w + 2;
        let mut data = vec![0u16; stride * (h + 2)];
        for y in 0..h {
            for x in 0..w {
                data[(y + 1) * stride + x + 1] = f(x, y);
            }
        }
        Self { w, h, stride, data }
    }
}

/// The coverage of a bitmap tip: 0 is no paint, the largest value is full paint.
#[derive(Debug)]
pub struct TipImage {
    w: u32,
    h: u32,
    bits: u8,
    /// Values with the full range of 16 bits, also for an 8-bit image.
    data: Vec<u16>,
    levels: OnceLock<Vec<Level>>,
}

impl PartialEq for TipImage {
    fn eq(&self, o: &Self) -> bool {
        (self.w, self.h, self.bits) == (o.w, o.h, o.bits) && self.data == o.data
    }
}

fn check_size(w: u32, h: u32, len: usize) -> Result<(), String> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("The image size {w} x {h} is not between 1 and {MAX_SIDE} pixels"));
    }
    if len != w as usize * h as usize {
        return Err(format!("The image has {len} values, but {w} x {h} pixels need {}", w as usize * h as usize));
    }
    Ok(())
}

impl TipImage {
    pub fn new8(w: u32, h: u32, data: Vec<u8>) -> Result<Self, String> {
        check_size(w, h, data.len())?;
        Ok(Self { w, h, bits: 8, data: data.iter().map(|v| *v as u16 * 257).collect(), levels: OnceLock::new() })
    }

    pub fn new16(w: u32, h: u32, data: Vec<u16>) -> Result<Self, String> {
        check_size(w, h, data.len())?;
        Ok(Self { w, h, bits: 16, data, levels: OnceLock::new() })
    }

    /// An 8-bit image from a function of the pixel centres.
    pub fn from_fn(w: u32, h: u32, mut f: impl FnMut(f32, f32) -> f32) -> Self {
        let (w, h) = (w.clamp(1, MAX_SIDE), h.clamp(1, MAX_SIDE));
        let mut data = Vec::with_capacity(w as usize * h as usize);
        for y in 0..h {
            for x in 0..w {
                data.push((f(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u16 * 257);
            }
        }
        Self { w, h, bits: 8, data, levels: OnceLock::new() }
    }

    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    /// Bits of each value in the source: 8 or 16.
    pub fn bits(&self) -> u8 {
        self.bits
    }

    /// Length of the longer side.
    pub fn side(&self) -> u32 {
        self.w.max(self.h)
    }

    pub fn to_vec8(&self) -> Vec<u8> {
        self.data.iter().map(|v| ((*v as u32 + 128) / 257) as u8).collect()
    }

    pub fn values(&self) -> &[u16] {
        &self.data
    }

    /// Removes empty rows and columns at the border. An empty image gives `None`.
    pub fn trimmed(&self) -> Option<TipImage> {
        let (w, h) = (self.w as usize, self.h as usize);
        let used = |x: usize, y: usize| self.data[y * w + x] >= 129;
        let y0 = (0..h).find(|y| (0..w).any(|x| used(x, *y)))?;
        let y1 = (0..h).rev().find(|y| (0..w).any(|x| used(x, *y)))?;
        let x0 = (0..w).find(|x| (y0..=y1).any(|y| used(*x, y)))?;
        let x1 = (0..w).rev().find(|x| (y0..=y1).any(|y| used(*x, y)))?;
        let mut data = Vec::with_capacity((x1 - x0 + 1) * (y1 - y0 + 1));
        for y in y0..=y1 {
            data.extend_from_slice(&self.data[y * w + x0..=y * w + x1]);
        }
        Some(TipImage { w: (x1 - x0 + 1) as u32, h: (y1 - y0 + 1) as u32, bits: self.bits, data, levels: OnceLock::new() })
    }

    /// The image in full size and its reduced copies. Pixel `i` of level `k` has the mean of
    /// the pixels from `i * 2^k` to `(i + 1) * 2^k`, so all levels have the same position.
    pub fn levels(&self) -> &[Level] {
        self.levels.get_or_init(|| {
            let w = self.w as usize;
            let mut out = vec![Level::from_fn(w, self.h as usize, |x, y| self.data[y * w + x])];
            while let Some(l) = out.last() {
                if l.w == 1 && l.h == 1 {
                    break;
                }
                let next = Level::from_fn(l.w.div_ceil(2), l.h.div_ceil(2), |x, y| {
                    let (x, y) = (2 * x, 2 * y);
                    ((l.get(x, y) + l.get(x + 1, y) + l.get(x, y + 1) + l.get(x + 1, y + 1) + 2) / 4) as u16
                });
                out.push(next);
            }
            out
        })
    }

    /// Mean coverage of the image, 0 to 1.
    pub fn mean(&self) -> f32 {
        (self.data.iter().map(|v| *v as u64).sum::<u64>() as f64 / (self.data.len() as f64 * 65535.0)) as f32
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawImage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    width: u32,
    height: u32,
    bits: u8,
    /// Base64 of zlib data. 16-bit values are big-endian.
    data: String,
}

fn pack(bytes: &[u8]) -> String {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    // A write to a vector cannot fail.
    let _ = z.write_all(bytes);
    base64_encode(&z.finish().unwrap_or_default())
}

fn unpack(r: &RawImage) -> Result<Vec<u8>, String> {
    if r.bits != 8 && r.bits != 16 {
        return Err("`bits` must be 8 or 16".into());
    }
    let n = r.width as u64 * r.height as u64;
    check_size(r.width, r.height, n.min(1 << 32).min(usize::MAX as u64) as usize)?;
    let len = n * (r.bits / 8) as u64;
    let packed = base64_decode(&r.data)?;
    // zlib cannot reduce data by more than a factor of about 1032.
    if len > packed.len() as u64 * 1100 + 64 {
        return Err("The image data is too short".into());
    }
    let mut out = Vec::new();
    ZlibDecoder::new(&packed[..]).take(len + 1).read_to_end(&mut out).map_err(|e| format!("The image data is damaged: {e}"))?;
    if out.len() as u64 != len {
        return Err(format!("The image data has {} bytes, but {len} bytes are necessary", out.len()));
    }
    Ok(out)
}

impl Serialize for TipImage {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let bytes = if self.bits == 8 { self.to_vec8() } else { self.data.iter().flat_map(|v| v.to_be_bytes()).collect() };
        RawImage { name: None, width: self.w, height: self.h, bits: self.bits, data: pack(&bytes) }.serialize(s)
    }
}

impl<'de> Deserialize<'de> for TipImage {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = RawImage::deserialize(d)?;
        let bytes = unpack(&r).map_err(serde::de::Error::custom)?;
        if r.bits == 8 {
            TipImage::new8(r.width, r.height, bytes)
        } else {
            TipImage::new16(r.width, r.height, bytes.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect())
        }
        .map_err(serde::de::Error::custom)
    }
}

/// A gray image that repeats without seams. 0 is black.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub name: String,
    w: u32,
    h: u32,
    data: Vec<u8>,
}

impl Pattern {
    pub fn new(name: &str, w: u32, h: u32, data: Vec<u8>) -> Result<Self, String> {
        check_size(w, h, data.len())?;
        Ok(Self { name: name.to_string(), w, h, data })
    }

    /// The gray values of a color image. Transparent pixels are white.
    pub fn from_rgba(name: &str, w: u32, h: u32, rgba: &[u8]) -> Result<Self, String> {
        let gray = rgba
            .chunks_exact(4)
            .map(|p| {
                let l = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                (255.0 + (l - 255.0) * p[3] as f32 / 255.0 + 0.5) as u8
            })
            .collect();
        Self::new(name, w, h, gray)
    }

    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

impl Serialize for Pattern {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        RawImage { name: Some(self.name.clone()), width: self.w, height: self.h, bits: 8, data: pack(&self.data) }.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Pattern {
    /// Reads the name of a built-in pattern or a complete image.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Name(String),
            Image(RawImage),
        }
        match Form::deserialize(d).map_err(|_| serde::de::Error::custom("a pattern is a name or an object with width, height, bits and data"))? {
            Form::Name(n) => super::library::pattern(&n).map(|p| (*p).clone()).ok_or_else(|| {
                serde::de::Error::custom(format!("unknown pattern `{n}`. The built-in patterns are: {}", super::library::pattern_names().join(", ")))
            }),
            Form::Image(r) => {
                if r.bits != 8 {
                    return Err(serde::de::Error::custom("a pattern must have 8 bits"));
                }
                let bytes = unpack(&r).map_err(serde::de::Error::custom)?;
                Pattern::new(r.name.as_deref().unwrap_or("Pattern"), r.width, r.height, bytes).map_err(serde::de::Error::custom)
            }
        }
    }
}

/// Changes the size of an image that repeats. Each new pixel is the mean of the area that it
/// covers. Use it only to make an image smaller.
pub fn reduce_area(src: &[f32], w: usize, h: usize, nw: usize, nh: usize) -> Vec<f32> {
    let spans = |n: usize, m: usize| -> Vec<Vec<(usize, f32)>> {
        let k = n as f64 / m as f64;
        (0..m)
            .map(|i| {
                let (a, b) = (i as f64 * k, (i + 1) as f64 * k);
                (a.floor() as usize..(b.ceil() as usize).min(n))
                    .map(|j| (j, (((j + 1) as f64).min(b) - (j as f64).max(a)).max(0.0) as f32 / k as f32))
                    .collect()
            })
            .collect()
    };
    let (sx, sy) = (spans(w, nw), spans(h, nh));
    let mut rows = vec![0.0f32; nw * h];
    for y in 0..h {
        for (x, s) in sx.iter().enumerate() {
            rows[y * nw + x] = s.iter().map(|(j, k)| src[y * w + j] * k).sum();
        }
    }
    let mut out = vec![0.0f32; nw * nh];
    for (y, s) in sy.iter().enumerate() {
        for (j, k) in s {
            for x in 0..nw {
                out[y * nw + x] += rows[j * nw + x] * k;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_keep_the_mean_and_the_position() {
        let t = TipImage::from_fn(37, 20, |x, y| if (10.0..26.0).contains(&x) && (4.0..12.0).contains(&y) { 1.0 } else { 0.1 });
        let sum: f64 = t.values().iter().map(|v| *v as f64).sum();
        for (k, l) in t.levels().iter().enumerate() {
            let s: f64 = l.data.iter().map(|v| *v as f64).sum::<f64>() * 4f64.powi(k as i32);
            assert!((s / sum - 1.0).abs() < 0.01, "level {k}: {s} {sum}");
        }
        assert_eq!(t.levels().last().map(|l| (l.w, l.h)), Some((1, 1)));
        // The same place of the image has the same value in level 0 and in level 2.
        assert!((t.levels()[0].sample(18.0, 8.0) - 1.0).abs() < 1e-3);
        assert!((t.levels()[2].sample(18.0 / 4.0, 8.0 / 4.0) - 1.0).abs() < 1e-3);
        for p in [(-3.0, 5.0), (500.0, 5.0), (5.0, -0.6), (5.0, 21.0), (f32::NAN, 1.0), (f32::INFINITY, 1.0)] {
            assert_eq!(t.levels()[0].sample(p.0, p.1), 0.0, "{p:?}");
        }
    }

    #[test]
    fn images_survive_json_and_damaged_data_gives_errors() {
        let a = TipImage::new8(5, 3, (0..15).map(|i| i * 17).collect()).unwrap();
        let b = TipImage::new16(2, 2, vec![0, 1, 40_000, 65_535]).unwrap();
        for t in [&a, &b] {
            let s = serde_json::to_string(t).unwrap();
            assert_eq!(&serde_json::from_str::<TipImage>(&s).unwrap(), t);
        }
        assert_eq!(a.to_vec8(), (0..15).map(|i| i * 17).collect::<Vec<u8>>());
        let good: serde_json::Value = serde_json::to_value(&a).unwrap();
        for (k, v) in [
            ("width", 6.into()),
            ("bits", 12.into()),
            ("data", "AAAA".into()),
            ("height", 100_000.into()),
            ("data", "%".into()),
            ("width", 8000.into()),
        ] {
            let mut j = good.clone();
            j[k] = v;
            assert!(serde_json::from_value::<TipImage>(j).is_err(), "{k}");
        }
        assert!(TipImage::new8(0, 3, vec![]).is_err());
        assert!(TipImage::new8(2, 2, vec![1]).is_err());
    }

    #[test]
    fn trimming_removes_the_empty_border() {
        let mut d = vec![0u8; 100];
        d[23] = 9;
        d[56] = 200;
        let t = TipImage::new8(10, 10, d).unwrap().trimmed().unwrap();
        assert_eq!((t.width(), t.height()), (4, 4));
        assert_eq!((t.to_vec8()[0], t.to_vec8()[15]), (9, 200));
        assert!(TipImage::new8(4, 4, vec![0; 16]).unwrap().trimmed().is_none());
    }

    #[test]
    fn reduction_keeps_the_mean() {
        let src: Vec<f32> = (0..70 * 33).map(|i| ((i * 7919) % 256) as f32 / 255.0).collect();
        let m = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        for (nw, nh) in [(70, 33), (35, 11), (13, 9), (1, 1)] {
            let r = reduce_area(&src, 70, 33, nw, nh);
            assert_eq!(r.len(), nw * nh);
            assert!((m(&r) - m(&src)).abs() < 1e-3);
        }
    }
}
