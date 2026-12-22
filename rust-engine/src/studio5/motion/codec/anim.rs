//! Writers for APNG and animated WebP. Both can replace pixels, so each frame needs only the box
//! with the changed pixels.

use std::collections::HashMap;

use rayon::prelude::*;

use super::png::{self, Color};
use super::{Area, changed_area, crop};
use crate::rt_core::raster::Surface;
use crate::studio5::motion::time::{SECOND, Ticks, gcd, scale_round};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Apng,
    WebP,
}

struct Step {
    area: Area,
    /// The pixels of `area`. With `over`, pixels that do not change are transparent.
    picture: Surface,
    over: bool,
    delay: Ticks,
}

pub struct Encoder {
    kind: Kind,
    plays: u32,
    last: Option<Surface>,
    steps: Vec<Step>,
    held: usize,
}

const HELD_LIMIT: usize = 3 << 30;

impl Encoder {
    pub fn new(kind: Kind, plays: u32) -> Encoder {
        Encoder { kind, plays, last: None, steps: Vec::new(), held: 0 }
    }

    pub fn push(&mut self, mut s: Surface, delay: Ticks) -> Result<(), String> {
        // The color of a transparent pixel has no meaning. One value makes equal pixels equal.
        s.data.par_chunks_exact_mut(4).filter(|p| p[3] == 0).for_each(|p| p.fill(0));
        let step = match &self.last {
            None => Step { area: (0, 0, s.w, s.h), picture: s.clone(), over: false, delay },
            Some(old) if (old.w, old.h) != (s.w, s.h) => return Err("All frames must have the same size".into()),
            Some(old) => {
                let Some(mut area) = changed_area(old, &s, |p, q| p != q) else {
                    if let Some(l) = self.steps.last_mut() {
                        l.delay += delay;
                    }
                    return Ok(());
                };
                if self.kind == Kind::WebP {
                    // The file stores half of the position.
                    area = (area.0 & !1, area.1 & !1, area.2 + (area.0 & 1), area.3 + (area.1 & 1));
                }
                let mut picture = crop(&s, area);
                let below = crop(old, area);
                // "Over" is exact when each changed pixel is opaque or covers an empty pixel.
                let over =
                    picture.data.chunks_exact(4).zip(below.data.chunks_exact(4)).all(|(p, q)| p == q || p[3] == 255 || (q[3] == 0 && p[3] > 0));
                if over {
                    picture.data.par_chunks_exact_mut(4).zip(below.data.par_chunks_exact(4)).filter(|(p, q)| p == q).for_each(|(p, _)| p.fill(0));
                }
                Step { area, picture, over, delay }
            }
        };
        self.held += step.picture.data.len();
        if self.held > HELD_LIMIT {
            return Err("The animation is too large. Use a smaller size or fewer frames.".into());
        }
        self.steps.push(step);
        self.last = Some(s);
        Ok(())
    }

    pub fn frames(&self) -> usize {
        self.steps.len()
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        let size = self.last.as_ref().map(|s| (s.w, s.h)).ok_or("An animation needs at least one frame")?;
        match self.kind {
            Kind::Apng => apng(&self.steps, size, self.plays),
            Kind::WebP => webp(&self.steps, size, self.plays),
        }
    }
}

/// The colors of all frames, when a palette can hold them.
fn palette(steps: &[Step]) -> Option<HashMap<[u8; 4], u8>> {
    let mut found: HashMap<[u8; 4], u8> = HashMap::new();
    for p in steps.iter().flat_map(|s| s.picture.data.chunks_exact(4)) {
        let key = [p[0], p[1], p[2], p[3]];
        if !found.contains_key(&key) {
            if found.len() == 256 {
                return None;
            }
            found.insert(key, found.len() as u8);
        }
    }
    Some(found)
}

/// Each delay as a fraction with 16-bit numbers. A delay that is not exact in this form uses
/// milliseconds, and the sum of all delays stays correct.
fn fraction(start: Ticks, delay: Ticks) -> (u16, u16) {
    let g = gcd(delay.max(0) as u64, SECOND as u64).max(1);
    if let (Ok(n), Ok(d)) = (u16::try_from(delay as u64 / g), u16::try_from(SECOND as u64 / g)) {
        return (n, d);
    }
    let ms = |t: Ticks| scale_round(t, 1000, SECOND);
    let d = ms(start + delay) - ms(start);
    if d <= 65_535 { (d as u16, 1000) } else { ((delay / SECOND).min(65_535) as u16, 1) }
}

fn apng(steps: &[Step], (w, h): (u32, u32), plays: u32) -> Result<Vec<u8>, String> {
    let colors = palette(steps);
    let opaque = steps.iter().all(|s| s.picture.data.chunks_exact(4).all(|p| p[3] == 255));
    let color = if colors.is_some() {
        Color::Palette
    } else if opaque {
        Color::Rgb
    } else {
        Color::Rgba
    };
    let mut out = png::SIGNATURE.to_vec();
    png::header(&mut out, w, h, color);
    png::chunk(&mut out, b"acTL", &[&(steps.len() as u32).to_be_bytes(), &plays.to_be_bytes()]);
    if let Some(c) = &colors {
        let mut list = vec![[0u8; 4]; c.len()];
        c.iter().for_each(|(k, i)| list[*i as usize] = *k);
        png::chunk(&mut out, b"PLTE", &[&list.iter().flat_map(|c| [c[0], c[1], c[2]]).collect::<Vec<u8>>()]);
        if list.iter().any(|c| c[3] < 255) {
            png::chunk(&mut out, b"tRNS", &[&list.iter().map(|c| c[3]).collect::<Vec<u8>>()]);
        }
    }
    let data: Vec<Vec<u8>> = steps
        .par_iter()
        .map(|s| {
            let p = &s.picture;
            match &colors {
                Some(c) => {
                    let numbers: Vec<u8> = p.data.chunks_exact(4).map(|q| c[&[q[0], q[1], q[2], q[3]]]).collect();
                    png::compress(&numbers, p.w as usize, color, 6)
                }
                None => png::compress(&png::rows(p, 0, 0, p.w, p.h, color), p.w as usize * color.channels(), color, 6),
            }
        })
        .collect();
    let (mut sequence, mut t) = (0u32, 0);
    for (i, (s, d)) in steps.iter().zip(&data).enumerate() {
        let (n, m) = fraction(t, s.delay);
        t += s.delay;
        let mut control = Vec::with_capacity(26);
        for v in [sequence, s.area.2, s.area.3, s.area.0, s.area.1] {
            control.extend_from_slice(&v.to_be_bytes());
        }
        control.extend_from_slice(&n.to_be_bytes());
        control.extend_from_slice(&m.to_be_bytes());
        control.extend_from_slice(&[0, s.over as u8]);
        png::chunk(&mut out, b"fcTL", &[&control]);
        sequence += 1;
        if i == 0 {
            png::chunk(&mut out, b"IDAT", &[d]);
        } else {
            png::chunk(&mut out, b"fdAT", &[&sequence.to_be_bytes(), d]);
            sequence += 1;
        }
    }
    png::chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn riff(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(kind);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

fn webp(steps: &[Step], (w, h): (u32, u32), plays: u32) -> Result<Vec<u8>, String> {
    let u24 = |v: u32| [v as u8, (v >> 8) as u8, (v >> 16) as u8];
    let images: Vec<Vec<u8>> = steps
        .par_iter()
        .map(|s| {
            let mut file = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut file)
                .encode(&s.picture.data, s.picture.w, s.picture.h, image::ExtendedColorType::Rgba8)
                .map_err(|e| format!("Cannot write a WebP frame: {e}"))?;
            // Behind the 12 bytes of the file header follow the chunks of the picture.
            file.get(12..).map(<[u8]>::to_vec).ok_or_else(|| "Cannot write a WebP frame".to_string())
        })
        .collect::<Result<_, _>>()?;
    let mut body = b"WEBP".to_vec();
    let mut info = vec![0b0001_0010, 0, 0, 0];
    info.extend_from_slice(&u24(w - 1));
    info.extend_from_slice(&u24(h - 1));
    riff(&mut body, b"VP8X", &info);
    let mut loops = vec![0u8; 4];
    loops.extend_from_slice(&(plays.min(65_535) as u16).to_le_bytes());
    riff(&mut body, b"ANIM", &loops);
    let ms = |t: Ticks| scale_round(t, 1000, SECOND);
    let mut t = 0;
    for (s, image) in steps.iter().zip(images) {
        let mut frame = Vec::with_capacity(image.len() + 16);
        for v in [s.area.0 / 2, s.area.1 / 2, s.area.2 - 1, s.area.3 - 1, (ms(t + s.delay) - ms(t)).clamp(0, 0xff_ffff) as u32] {
            frame.extend_from_slice(&u24(v));
        }
        t += s.delay;
        frame.push(if s.over { 0 } else { 2 });
        frame.extend(image);
        riff(&mut body, b"ANMF", &frame);
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    riff(&mut out, b"RIFF", &body);
    Ok(out)
}
