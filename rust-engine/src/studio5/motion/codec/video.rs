//! Writers for AVI, QuickTime MOV and Y4M.

use rayon::prelude::*;

use super::png;
use crate::rt_core::raster::Surface;
use crate::studio5::motion::time::{FrameRate, SECOND, Ticks, scale_round};

/// Removes the transparency: the picture on an even background.
pub fn flatten(s: &mut Surface, matte: [u8; 3]) {
    s.data.par_chunks_exact_mut(4).filter(|p| p[3] < 255).for_each(|p| {
        let a = p[3] as u32;
        (0..3).for_each(|c| p[c] = ((p[c] as u32 * a + matte[c] as u32 * (255 - a) + 127) / 255) as u8);
        p[3] = 255;
    });
}

pub fn jpeg(s: &Surface, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode(&png::rows(s, 0, 0, s.w, s.h, png::Color::Rgb), s.w, s.h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("Cannot write a JPEG frame: {e}"))?;
    Ok(out)
}

/// Stereo sound with 16 bits, for the video files.
pub struct Pcm {
    pub rate: u32,
    pub data: Vec<u8>,
}

impl Pcm {
    /// The part of the sound for the time from `a` to `b`.
    fn part(&self, a: Ticks, b: Ticks) -> &[u8] {
        let at = |t: Ticks| (scale_round(t, self.rate as i64, SECOND).max(0) as usize * 4).min(self.data.len());
        &self.data[at(a)..at(b)]
    }
}

fn le(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(id);
    le(out, &[data.len() as u32]);
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

fn list(kind: &[u8; 4], parts: &[u8]) -> Vec<u8> {
    let mut out = b"LIST".to_vec();
    le(&mut out, &[parts.len() as u32 + 4]);
    out.extend_from_slice(kind);
    out.extend_from_slice(parts);
    out
}

/// An AVI file with JPEG frames and an index.
pub fn avi(frames: &[Vec<u8>], (w, h): (u32, u32), rate: FrameRate, sound: Option<&Pcm>) -> Result<Vec<u8>, String> {
    let count = frames.len() as u32;
    let total: u64 = frames.iter().map(|f| f.len() as u64 + 25).sum::<u64>() + sound.map_or(0, |s| s.data.len() as u64 + frames.len() as u64 * 25);
    if total > 0xf000_0000 {
        return Err("The AVI file would be larger than 3.7 GB. Use MOV, a smaller size or a lower quality.".into());
    }
    let largest = frames.iter().map(Vec::len).max().unwrap_or(0) as u32;
    let mut avih = Vec::new();
    le(&mut avih, &[(1_000_000.0 / rate.fps()).round() as u32, 0, 0, 0x110, count, 0, 1 + sound.is_some() as u32, largest, w, h, 0, 0, 0, 0]);
    let mut strh = b"vidsMJPG".to_vec();
    le(&mut strh, &[0, 0, 0, rate.den(), rate.num(), 0, count, largest, u32::MAX, 0, 0, w | h << 16]);
    let mut strf = Vec::new();
    le(&mut strf, &[40, w, h, 1 | 24 << 16, u32::from_le_bytes(*b"MJPG"), w * h * 3, 0, 0, 0, 0]);
    let mut stream = Vec::new();
    chunk(&mut stream, b"strh", &strh);
    chunk(&mut stream, b"strf", &strf);
    let mut header = Vec::new();
    chunk(&mut header, b"avih", &avih);
    header.extend(list(b"strl", &stream));
    if let Some(s) = sound {
        let mut strh = b"auds\0\0\0\0".to_vec();
        le(&mut strh, &[0, 0, 0, 4, s.rate * 4, 0, s.data.len() as u32 / 4, s.rate * 4, u32::MAX, 4, 0, 0]);
        let mut strf = Vec::new();
        le(&mut strf, &[1 | 2 << 16, s.rate, s.rate * 4, 4 | 16 << 16]);
        let mut stream = Vec::new();
        chunk(&mut stream, b"strh", &strh);
        chunk(&mut stream, b"strf", &strf);
        header.extend(list(b"strl", &stream));
    }
    let mut movi = b"movi".to_vec();
    let mut index = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        le(&mut index, &[u32::from_le_bytes(*b"00dc"), 0x10, movi.len() as u32, f.len() as u32]);
        chunk(&mut movi, b"00dc", f);
        if let Some(s) = sound {
            let end = if i + 1 == frames.len() { Ticks::MAX / 4 } else { rate.frame_start(i as i64 + 1) };
            let part = s.part(rate.frame_start(i as i64), end);
            if !part.is_empty() {
                le(&mut index, &[u32::from_le_bytes(*b"01wb"), 0x10, movi.len() as u32, part.len() as u32]);
                chunk(&mut movi, b"01wb", part);
            }
        }
    }
    let mut body = b"AVI ".to_vec();
    body.extend(list(b"hdrl", &header));
    body.extend_from_slice(b"LIST");
    le(&mut body, &[movi.len() as u32]);
    body.extend(movi);
    chunk(&mut body, b"idx1", &index);
    let mut out = b"RIFF".to_vec();
    le(&mut out, &[body.len() as u32]);
    out.extend(body);
    Ok(out)
}

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size: usize = parts.iter().map(|p| p.len()).sum::<usize>() + 8;
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

fn be(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

const MATRIX: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];

/// Groups equal values that follow each other.
fn runs(values: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for v in values {
        match out.len() {
            n if n >= 2 && out[n - 1] == *v => out[n - 2] += 1,
            _ => out.extend([1, *v]),
        }
    }
    out
}

struct Track {
    video: Option<(u32, u32)>,
    scale: u32,
    description: Vec<u8>,
    durations: Vec<u32>,
    /// The size of all samples, or the size of each sample.
    sizes: Result<(u32, u32), Vec<u32>>,
    samples_in_chunk: Vec<u32>,
    offsets: Vec<u64>,
}

fn trak(id: u32, t: &Track, movie_scale: u32, large: bool) -> (Vec<u8>, u32) {
    let units: u64 = match t.sizes {
        Ok((_, n)) => n as u64,
        Err(_) => t.durations.iter().map(|d| *d as u64).sum(),
    };
    let duration = (units * movie_scale as u64 / t.scale as u64) as u32;
    let mut tkhd = be(&[7, 0, 0, id, 0, duration, 0, 0, 0, if t.video.is_some() { 0 } else { 0x0100_0000 }]);
    tkhd.extend(be(&MATRIX));
    let (w, h) = t.video.unwrap_or_default();
    tkhd.extend(be(&[w << 16, h << 16]));
    let mdhd = be(&[0, 0, 0, t.scale, units as u32, 0]);
    let (kind, name): (&[u8; 4], &[u8]) = if t.video.is_some() { (b"vide", b"\x05Video") } else { (b"soun", b"\x05Sound") };
    let hdlr = atom(b"hdlr", &[&be(&[0]), b"mhlr", kind, &be(&[0, 0, 0]), name]);
    let data_handler = atom(b"hdlr", &[&be(&[0]), b"dhlr", b"url ", &be(&[0, 0, 0]), b"\x04Data"]);
    let media = match t.video {
        Some(_) => atom(b"vmhd", &[&be(&[1, 0, 0])]),
        None => atom(b"smhd", &[&be(&[0, 0])]),
    };
    let dinf = atom(b"dinf", &[&atom(b"dref", &[&be(&[0, 1]), &atom(b"url ", &[&be(&[1])])])]);
    let times = match t.sizes {
        Ok((_, n)) => vec![n, 1],
        Err(_) => runs(&t.durations),
    };
    let stts = atom(b"stts", &[&be(&[0, times.len() as u32 / 2]), &be(&times)]);
    let mut stsc: Vec<u32> = Vec::new();
    for (i, n) in t.samples_in_chunk.iter().enumerate() {
        if stsc.len() < 3 || stsc[stsc.len() - 2] != *n {
            stsc.extend([i as u32 + 1, *n, 1]);
        }
    }
    let stsc = atom(b"stsc", &[&be(&[0, stsc.len() as u32 / 3]), &be(&stsc)]);
    let stsz = match &t.sizes {
        Ok((size, n)) => atom(b"stsz", &[&be(&[0, *size, *n])]),
        Err(list) => atom(b"stsz", &[&be(&[0, 0, list.len() as u32]), &be(list)]),
    };
    let places = if large {
        atom(b"co64", &[&be(&[0, t.offsets.len() as u32]), &t.offsets.iter().flat_map(|o| o.to_be_bytes()).collect::<Vec<u8>>()])
    } else {
        atom(b"stco", &[&be(&[0, t.offsets.len() as u32]), &be(&t.offsets.iter().map(|o| *o as u32).collect::<Vec<u32>>())])
    };
    let stbl = atom(b"stbl", &[&atom(b"stsd", &[&be(&[0, 1]), &t.description]), &stts, &stsc, &stsz, &places]);
    let minf = atom(b"minf", &[&media, &data_handler, &dinf, &stbl]);
    let mdia = atom(b"mdia", &[&atom(b"mdhd", &[&mdhd]), &hdlr, &minf]);
    (atom(b"trak", &[&atom(b"tkhd", &[&tkhd]), &mdia]), duration)
}

/// A QuickTime file with JPEG or PNG frames. Each frame has its own duration.
pub fn mov(
    frames: &[Vec<u8>],
    (w, h): (u32, u32),
    delays: &[Ticks],
    rate: Option<FrameRate>,
    is_png: bool,
    sound: Option<&Pcm>,
) -> Result<Vec<u8>, String> {
    // A fixed rate is exact in its own time scale.
    let (scale, durations): (u32, Vec<u32>) = match rate {
        Some(r) => (r.num(), vec![r.den(); frames.len()]),
        None => {
            let at = |t: Ticks| scale_round(t, 90_000, SECOND);
            let mut t = 0;
            let list = delays.iter().map(|d| {
                t += d;
                (at(t) - at(t - d)) as u32
            });
            (90_000, list.collect())
        }
    };
    let mut out = atom(b"ftyp", &[b"qt  ", &be(&[0x2005_0300]), b"qt  "]);
    let bytes: u64 = frames.iter().map(|f| f.len() as u64).sum::<u64>() + sound.map_or(0, |s| s.data.len() as u64);
    let large = bytes > 0xf000_0000;
    out.extend(be(&[1]));
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&(bytes + 16).to_be_bytes());
    let (mut offsets, mut sound_offsets, mut sound_counts) = (Vec::new(), Vec::new(), Vec::new());
    let mut t = 0;
    for (i, f) in frames.iter().enumerate() {
        offsets.push(out.len() as u64);
        out.extend_from_slice(f);
        let next = t + delays[i];
        if let Some(s) = sound {
            let part = s.part(t, if i + 1 == frames.len() { Ticks::MAX / 4 } else { next });
            if !part.is_empty() {
                sound_offsets.push(out.len() as u64);
                sound_counts.push(part.len() as u32 / 4);
                out.extend_from_slice(part);
            }
        }
        t = next;
    }
    let half = |v: u32| (v as u16).to_be_bytes();
    let mut entry = be(&[0]);
    entry.extend(be(&[1, 0]));
    entry.extend_from_slice(b"\0\0\0\0");
    entry.extend(be(&[0x200, 0x200]));
    entry.extend_from_slice(&half(w));
    entry.extend_from_slice(&half(h));
    entry.extend(be(&[72 << 16, 72 << 16, 0]));
    entry.extend_from_slice(&half(1));
    let mut name = [0u8; 32];
    let text: &[u8] = if is_png { b"\x03PNG" } else { b"\x04JPEG" };
    name[..text.len()].copy_from_slice(text);
    entry.extend_from_slice(&name);
    entry.extend_from_slice(&half(if is_png { 32 } else { 24 }));
    entry.extend_from_slice(&[0xff, 0xff]);
    let video = Track {
        video: Some((w, h)),
        scale,
        description: atom(if is_png { b"png " } else { b"jpeg" }, &[&entry]),
        durations,
        sizes: Err(frames.iter().map(|f| f.len() as u32).collect()),
        samples_in_chunk: vec![1; frames.len()],
        offsets,
    };
    let (video_trak, video_length) = trak(1, &video, 90_000, large);
    let mut traks = video_trak;
    let mut length = video_length;
    if let Some(s) = sound {
        let mut entry = be(&[0, 1, 0, 0]);
        entry.extend_from_slice(&half(2));
        entry.extend_from_slice(&half(16));
        entry.extend(be(&[0, s.rate << 16]));
        let track = Track {
            video: None,
            scale: s.rate,
            description: atom(b"sowt", &[&entry]),
            durations: Vec::new(),
            sizes: Ok((4, s.data.len() as u32 / 4)),
            samples_in_chunk: sound_counts,
            offsets: sound_offsets,
        };
        let (t, d) = trak(2, &track, 90_000, large);
        traks.extend(t);
        length = length.max(d);
    }
    let mut mvhd = be(&[0, 0, 0, 90_000, length, 0x1_0000, 0x0100_0000, 0, 0]);
    mvhd.extend(be(&MATRIX));
    mvhd.extend(be(&[0, 0, 0, 0, 0, 0, 3]));
    out.extend(atom(b"moov", &[&atom(b"mvhd", &[&mvhd]), &traks]));
    Ok(out)
}

pub fn y4m_header((w, h): (u32, u32), rate: FrameRate, full_chroma: bool) -> Vec<u8> {
    let chroma = if full_chroma { "444" } else { "420jpeg" };
    format!("YUV4MPEG2 W{w} H{h} F{}:{} Ip A1:1 C{chroma} XCOLORRANGE=LIMITED\n", rate.num(), rate.den()).into_bytes()
}

/// One Y4M frame: BT.601 with the video range, 16 to 235.
pub fn y4m_frame(s: &Surface, full_chroma: bool) -> Vec<u8> {
    let (w, h) = (s.w as usize, s.h as usize);
    let rgb = |x: usize, y: usize| {
        let p = &s.data[(y.min(h - 1) * w + x.min(w - 1)) * 4..][..3];
        [p[0] as f32, p[1] as f32, p[2] as f32]
    };
    let mut out = b"FRAME\n".to_vec();
    out.extend(s.data.chunks_exact(4).map(|p| (16.5 + (65.481 * p[0] as f32 + 128.553 * p[1] as f32 + 24.966 * p[2] as f32) / 255.0) as u8));
    let k = if full_chroma { 1 } else { 2 };
    let plane = |c: [f32; 3]| -> Vec<u8> {
        (0..h.div_ceil(k))
            .flat_map(|y| {
                (0..w.div_ceil(k)).map(move |x| {
                    let mut sum = 0.0;
                    for (dx, dy) in (0..k * k).map(|i| (i % k, i / k)) {
                        let p = rgb(x * k + dx, y * k + dy);
                        sum += c[0] * p[0] + c[1] * p[1] + c[2] * p[2];
                    }
                    (128.5 + sum / (k * k) as f32 / 255.0) as u8
                })
            })
            .collect()
    };
    out.extend(plane([-37.797, -74.203, 112.0]));
    out.extend(plane([112.0, -93.786, -18.214]));
    out
}
