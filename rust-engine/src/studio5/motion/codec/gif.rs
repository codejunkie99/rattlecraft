//! GIF89a writer: color reduction, dither, frame differences and LZW compression.

use std::collections::HashMap;

use rayon::prelude::*;

use super::{Area, changed_area, crop, union};
use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    None,
    FloydSteinberg,
    Ordered,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// The number of colors, 2 to 256. A transparent GIF uses one of them for transparency.
    pub colors: usize,
    pub dither: Dither,
    /// Strength of the dither, 0 to 1.
    pub amount: f32,
    /// One palette for all frames.
    pub global: bool,
    /// The color behind partly transparent pixels. `None` makes a pixel opaque from alpha 128.
    pub matte: Option<[u8; 3]>,
    pub transparency: bool,
    /// A pixel keeps its old color when no channel changes by more than this value.
    pub tolerance: u8,
    /// How often the animation plays. 0 means forever.
    pub plays: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self { colors: 256, dither: Dither::FloydSteinberg, amount: 1.0, global: false, matte: None, transparency: true, tolerance: 0, plays: 0 }
    }
}

/// One image block. The alpha of `picture` is 0 for pixels that do not change.
struct Block {
    area: Area,
    picture: Surface,
    delay: u16,
    clear_after: bool,
}

pub struct Encoder {
    options: Options,
    size: Option<(u32, u32)>,
    /// What the viewer shows before the waiting frame.
    canvas: Surface,
    waiting: Option<(Surface, u32)>,
    blocks: Vec<Block>,
    body: Vec<u8>,
    held: usize,
    pub frames: usize,
}

/// The memory limit for the blocks of an animation with one global palette.
const HELD_LIMIT: usize = 2 << 30;

impl Encoder {
    pub fn new(options: Options) -> Encoder {
        Encoder { options, size: None, canvas: Surface::blank(1, 1), waiting: None, blocks: Vec::new(), body: Vec::new(), held: 0, frames: 0 }
    }

    /// Adds a frame with its delay in 1/100 s. All frames must have the same size.
    pub fn push(&mut self, mut s: Surface, delay: u32) -> Result<(), String> {
        if *self.size.get_or_insert((s.w, s.h)) != (s.w, s.h) {
            return Err("All frames of a GIF must have the same size".into());
        }
        self.flatten(&mut s);
        if self.waiting.is_none() {
            self.canvas = Surface::blank(s.w, s.h);
        }
        if let Some((old, d)) = &mut self.waiting {
            let t = self.options.tolerance;
            if old
                .data
                .par_chunks(4096)
                .zip(s.data.par_chunks(4096))
                .all(|(a, b)| a.chunks_exact(4).zip(b.chunks_exact(4)).all(|(p, q)| !changed(p, q, t)))
            {
                *d += delay;
                return Ok(());
            }
            self.flush(Some(&s))?;
        }
        self.waiting = Some((s, delay));
        Ok(())
    }

    /// A GIF pixel is opaque or transparent.
    fn flatten(&self, s: &mut Surface) {
        let (matte, keep) = (self.options.matte, self.options.transparency);
        s.data.par_chunks_exact_mut(4).for_each(|p| {
            let a = p[3] as u32;
            if keep && (a == 0 || (matte.is_none() && a < 128)) {
                p.copy_from_slice(&[0; 4]);
                return;
            }
            if a < 255 && (matte.is_some() || !keep) {
                let m = matte.unwrap_or([255; 3]);
                (0..3).for_each(|c| p[c] = ((p[c] as u32 * a + m[c] as u32 * (255 - a) + 127) / 255) as u8);
            }
            p[3] = 255;
        });
    }

    /// Writes the waiting frame. The next frame decides whether its area must become empty.
    fn flush(&mut self, next: Option<&Surface>) -> Result<(), String> {
        let Some((s, delay)) = self.waiting.take() else { return Ok(()) };
        let t = self.options.tolerance;
        let vanish = next.and_then(|n| changed_area(&s, n, |p, q| p[3] > 0 && q[3] == 0));
        let area = changed_area(&self.canvas, &s, |p, q| changed(p, q, t));
        let first = self.frames == 0;
        let mut area = if first { (0, 0, s.w, s.h) } else { area.unwrap_or((0, 0, 1, 1)) };
        if let Some(v) = vanish {
            area = union(area, v);
        }
        let mut picture = crop(&s, area);
        let old = crop(&self.canvas, area);
        picture.data.par_chunks_exact_mut(4).zip(old.data.par_chunks_exact(4)).for_each(|(p, q)| {
            if !changed(q, p, t) {
                p.copy_from_slice(&[0; 4]);
            }
        });
        // The canvas gets the new pixels. With a tolerance it keeps the older similar ones.
        for y in 0..area.3 {
            for x in 0..area.2 {
                let (i, o) = ((y * area.2 + x) as usize * 4, ((y + area.1) * s.w + x + area.0) as usize * 4);
                if vanish.is_some() {
                    self.canvas.data[o..o + 4].copy_from_slice(&[0; 4]);
                } else if picture.data[i + 3] > 0 {
                    self.canvas.data[o..o + 4].copy_from_slice(&picture.data[i..i + 4]);
                }
            }
        }
        self.frames += 1;
        self.held += picture.data.len();
        // A longer delay does not fit into the field. Then the frame has more than one block.
        let mut rest = delay;
        while rest > 65_535 {
            let clear_after = false;
            let part = if self.blocks.last().is_none() || rest == delay { picture.clone() } else { Surface::blank(1, 1) };
            let a = if part.w == area.2 && part.h == area.3 { area } else { (0, 0, 1, 1) };
            self.blocks.push(Block { area: a, picture: part, delay: 65_535, clear_after });
            rest -= 65_535;
            picture.data.par_chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[0; 4]));
        }
        self.blocks.push(Block { area, picture, delay: rest as u16, clear_after: vanish.is_some() });
        if self.options.global {
            if self.held > HELD_LIMIT {
                return Err("The animation is too large for one global palette. Use local palettes.".into());
            }
        } else if self.blocks.len() >= 8 {
            self.write(None);
        }
        Ok(())
    }

    fn write(&mut self, palette: Option<&[[u8; 3]]>) {
        let o = &self.options;
        let parts: Vec<Vec<u8>> = self.blocks.par_iter().map(|b| block(b, palette, o)).collect();
        parts.into_iter().for_each(|p| self.body.extend(p));
        self.blocks.clear();
        self.held = 0;
    }

    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        self.flush(None)?;
        let (w, h) = self.size.ok_or("An animation needs at least one frame")?;
        let palette = self.options.global.then(|| {
            let pictures: Vec<&Surface> = self.blocks.iter().map(|b| &b.picture).collect();
            reduce(&pictures, self.options.colors - 1)
        });
        self.write(palette.as_deref());
        let mut out = b"GIF89a".to_vec();
        out.extend_from_slice(&(w as u16).to_le_bytes());
        out.extend_from_slice(&(h as u16).to_le_bytes());
        match &palette {
            Some(p) => {
                let bits = table_bits(p.len() + 1);
                out.extend_from_slice(&[0xf0 | (bits - 1), 0, 0]);
                table(&mut out, p, bits);
            }
            None => out.extend_from_slice(&[0x70, 0, 0]),
        }
        // The file stores how often the animation repeats. Without this block it plays one time.
        if self.options.plays != 1 {
            let repeats = if self.options.plays == 0 { 0 } else { (self.options.plays - 1).min(65_535) as u16 };
            out.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01");
            out.extend_from_slice(&repeats.to_le_bytes());
            out.push(0);
        }
        out.extend(self.body);
        out.push(0x3b);
        Ok(out)
    }
}

fn changed(old: &[u8], new: &[u8], tolerance: u8) -> bool {
    old[3] != new[3] || (new[3] > 0 && (0..3).any(|c| old[c].abs_diff(new[c]) > tolerance))
}

fn table_bits(colors: usize) -> u8 {
    (1u8..8).find(|b| colors <= 1usize << *b).unwrap_or(8)
}

fn table(out: &mut Vec<u8>, p: &[[u8; 3]], bits: u8) {
    p.iter().for_each(|c| out.extend_from_slice(c));
    out.resize(out.len() + ((1usize << bits) - p.len()) * 3, 0);
}

fn block(b: &Block, global: Option<&[[u8; 3]]>, o: &Options) -> Vec<u8> {
    let local;
    let colors: &[[u8; 3]] = match global {
        Some(p) => p,
        None => {
            local = reduce(&[&b.picture], o.colors - 1);
            &local
        }
    };
    let clear = colors.len() as u8;
    let bits = table_bits(colors.len() + 1);
    let mut out = vec![0x21, 0xf9, 4, if b.clear_after { 0b1001 } else { 0b0101 }];
    out.extend_from_slice(&b.delay.to_le_bytes());
    out.extend_from_slice(&[clear, 0, 0x2c]);
    for v in [b.area.0, b.area.1, b.area.2, b.area.3] {
        out.extend_from_slice(&(v as u16).to_le_bytes());
    }
    if global.is_some() {
        out.push(0);
    } else {
        out.push(0x80 | (bits - 1));
        table(&mut out, colors, bits);
    }
    lzw(&map(&b.picture, (b.area.0, b.area.1), colors, clear, o), bits.max(2), &mut out);
    out
}

struct Cell {
    count: f64,
    sum: [f64; 3],
}

/// Finds up to `max` colors for the opaque pixels of some pictures. A picture with few colors keeps
/// its exact colors.
pub fn reduce(pictures: &[&Surface], max: usize) -> Vec<[u8; 3]> {
    let max = max.clamp(1, 255);
    let mut exact: HashMap<[u8; 3], ()> = HashMap::new();
    let mut last = [0u8; 4];
    'all: for s in pictures {
        for p in s.data.chunks_exact(4).filter(|p| p[3] > 0) {
            if p != last {
                last.copy_from_slice(p);
                exact.insert([p[0], p[1], p[2]], ());
                if exact.len() > max {
                    break 'all;
                }
            }
        }
    }
    if exact.len() <= max {
        let mut v: Vec<[u8; 3]> = exact.into_keys().collect();
        v.sort_unstable();
        if v.is_empty() {
            v.push([0; 3]);
        }
        return v;
    }
    // A histogram with 6 bits for each channel, with the exact mean of each cell.
    let mut table: Vec<[u64; 4]> = vec![[0; 4]; 1 << 18];
    for p in pictures.iter().flat_map(|s| s.data.chunks_exact(4)).filter(|p| p[3] > 0) {
        let c = &mut table[cell(p[0], p[1], p[2])];
        c[0] += 1;
        (0..3).for_each(|i| c[i + 1] += p[i] as u64);
    }
    let cells: Vec<Cell> =
        table.iter().filter(|c| c[0] > 0).map(|c| Cell { count: c[0] as f64, sum: [c[1] as f64, c[2] as f64, c[3] as f64] }).collect();
    let mean = |c: &Cell| c.sum.map(|s| s / c.count);
    // Median cut: the box with the largest error splits at its mean.
    let mut boxes: Vec<Vec<usize>> = vec![(0..cells.len()).collect()];
    let stats = |b: &[usize]| -> (f64, usize, f64) {
        let n: f64 = b.iter().map(|i| cells[*i].count).sum();
        let mut best = (-1.0, 0, 0.0);
        for axis in 0..3 {
            let m = b.iter().map(|i| cells[*i].sum[axis]).sum::<f64>() / n;
            let error: f64 = b.iter().map(|i| cells[*i].count * (mean(&cells[*i])[axis] - m).powi(2)).sum::<f64>() * WEIGHT[axis];
            if error > best.0 {
                best = (error, axis, m);
            }
        }
        best
    };
    let mut errors = vec![stats(&boxes[0])];
    while boxes.len() < max {
        let Some(i) = (0..boxes.len()).filter(|i| boxes[*i].len() > 1).max_by(|a, b| errors[*a].0.total_cmp(&errors[*b].0)) else { break };
        let (error, axis, middle) = errors[i];
        if error <= 0.0 {
            break;
        }
        let (low, high): (Vec<usize>, Vec<usize>) = boxes[i].iter().partition(|c| mean(&cells[**c])[axis] <= middle);
        if low.is_empty() || high.is_empty() {
            errors[i].0 = 0.0;
            continue;
        }
        errors[i] = stats(&low);
        errors.push(stats(&high));
        boxes[i] = low;
        boxes.push(high);
    }
    let center = |b: &[usize]| -> Option<[f64; 3]> {
        let n: f64 = b.iter().map(|i| cells[*i].count).sum();
        (n > 0.0).then(|| [0, 1, 2].map(|a| b.iter().map(|i| cells[*i].sum[a]).sum::<f64>() / n))
    };
    let mut centers: Vec<[f64; 3]> = boxes.iter().filter_map(|b| center(b)).collect();
    // K-means steps move each color to the center of the pixels that use it.
    for _ in 0..3 {
        let owner: Vec<usize> = cells
            .par_iter()
            .map(|c| {
                let m = mean(c);
                let d = |k: &[f64; 3]| (0..3).map(|a| WEIGHT[a] * (k[a] - m[a]).powi(2)).sum::<f64>();
                (0..centers.len()).min_by(|a, b| d(&centers[*a]).total_cmp(&d(&centers[*b]))).unwrap_or(0)
            })
            .collect();
        let mut groups = vec![Vec::new(); centers.len()];
        owner.iter().enumerate().for_each(|(i, o)| groups[*o].push(i));
        for (k, g) in centers.iter_mut().zip(&groups) {
            if let Some(c) = center(g) {
                *k = c;
            }
        }
    }
    let mut out: Vec<[u8; 3]> = centers.iter().map(|c| c.map(|v| v.round().clamp(0.0, 255.0) as u8)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The eye sees differences in green best and in blue least.
const WEIGHT: [f64; 3] = [2.0, 4.0, 3.0];

fn cell(r: u8, g: u8, b: u8) -> usize {
    ((r as usize >> 2) << 12) | ((g as usize >> 2) << 6) | (b as usize >> 2)
}

/// Finds the nearest color. It remembers the result for each color cell.
struct Nearest<'a> {
    colors: &'a [[u8; 3]],
    exact: HashMap<[u8; 3], u8>,
    cells: Vec<u16>,
}

impl Nearest<'_> {
    fn find(&mut self, c: [u8; 3]) -> u8 {
        if let Some(i) = self.exact.get(&c) {
            return *i;
        }
        let k = cell(c[0], c[1], c[2]);
        if self.cells[k] == u16::MAX {
            let d = |p: &[u8; 3]| -> i32 { (0..3).map(|a| WEIGHT[a] as i32 * (p[a] as i32 - c[a] as i32).pow(2)).sum() };
            self.cells[k] = (0..self.colors.len()).min_by_key(|i| d(&self.colors[*i])).unwrap_or(0) as u16;
        }
        self.cells[k] as u8
    }
}

/// Changes pixels to palette numbers. `origin` keeps an ordered dither in place when a frame has
/// only a part of the picture.
fn map(s: &Surface, origin: (u32, u32), colors: &[[u8; 3]], clear: u8, o: &Options) -> Vec<u8> {
    let exact = colors.iter().enumerate().map(|(i, c)| (*c, i as u8)).collect();
    let mut near = Nearest { colors, exact, cells: vec![u16::MAX; 1 << 18] };
    let (w, h) = (s.w as usize, s.h as usize);
    let mut out = vec![clear; w * h];
    let clamp = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    match o.dither {
        Dither::FloydSteinberg if o.amount > 0.0 => {
            let mut now = vec![[0.0f32; 3]; w + 2];
            let mut next = vec![[0.0f32; 3]; w + 2];
            for y in 0..h {
                // Each second row runs from right to left, so the pattern has no direction.
                let back = y % 2 == 1;
                for k in 0..w {
                    let x = if back { w - 1 - k } else { k };
                    let p = &s.data[(y * w + x) * 4..][..4];
                    if p[3] == 0 {
                        continue;
                    }
                    let want = [0, 1, 2].map(|c| p[c] as f32 + now[x + 1][c] * o.amount);
                    let i = near.find(want.map(clamp));
                    out[y * w + x] = i;
                    let e = [0, 1, 2].map(|c| (want[c] - colors[i as usize][c] as f32).clamp(-64.0, 64.0));
                    let (ahead, behind) = if back { (x, x + 2) } else { (x + 2, x) };
                    for c in 0..3 {
                        now[ahead][c] += e[c] * 7.0 / 16.0;
                        next[behind][c] += e[c] * 3.0 / 16.0;
                        next[x + 1][c] += e[c] * 5.0 / 16.0;
                        next[ahead][c] += e[c] / 16.0;
                    }
                }
                std::mem::swap(&mut now, &mut next);
                next.fill([0.0; 3]);
            }
        }
        _ => {
            let step = if o.dither == Dither::Ordered { o.amount * 255.0 / (colors.len() as f32).cbrt() } else { 0.0 };
            for (n, (p, v)) in s.data.chunks_exact(4).zip(&mut out).enumerate() {
                if p[3] > 0 {
                    let (x, y) = ((n % w) as u32 + origin.0, (n / w) as u32 + origin.1);
                    let d = (bayer(x, y) as f32 + 0.5) / 64.0 - 0.5;
                    *v = near.find([p[0], p[1], p[2]].map(|c| clamp(c as f32 + d * step)));
                }
            }
        }
    }
    out
}

/// The 8 x 8 ordered dither matrix: 0 to 63.
fn bayer(x: u32, y: u32) -> u32 {
    (0..3).fold(0, |v, i| {
        let (a, b) = ((x >> i) & 1, (y >> i) & 1);
        v | ((((a ^ b) << 1) | b) << (2 * (2 - i)))
    })
}

/// LZW compression with codes of variable length, in blocks of up to 255 bytes.
fn lzw(data: &[u8], bits: u8, out: &mut Vec<u8>) {
    out.push(bits);
    let mut packed: Vec<u8> = Vec::with_capacity(data.len() / 2);
    let (mut buffer, mut used) = (0u32, 0u32);
    let mut emit = |code: u16, width: u32| {
        buffer |= (code as u32) << used;
        used += width;
        while used >= 8 {
            packed.push(buffer as u8);
            buffer >>= 8;
            used -= 8;
        }
    };
    let (clear, end) = (1u16 << bits, (1u16 << bits) + 1);
    const SIZE: usize = 1 << 13;
    let mut keys = vec![u32::MAX; SIZE];
    let mut values = vec![0u16; SIZE];
    let (mut width, mut next) = (bits as u32 + 1, end + 1);
    emit(clear, width);
    let mut prefix = data.first().copied().unwrap_or(0) as u16;
    for b in data.iter().skip(1) {
        let key = (prefix as u32) << 8 | *b as u32;
        let mut slot = (key.wrapping_mul(0x9e37_79b1) >> 19) as usize;
        while keys[slot] != u32::MAX && keys[slot] != key {
            slot = (slot + 1) % SIZE;
        }
        if keys[slot] == key {
            prefix = values[slot];
            continue;
        }
        emit(prefix, width);
        if next < 4096 {
            (keys[slot], values[slot]) = (key, next);
            if next == 1 << width {
                width += 1;
            }
            next += 1;
        } else {
            emit(clear, width);
            keys.fill(u32::MAX);
            (width, next) = (bits as u32 + 1, end + 1);
        }
        prefix = *b as u16;
    }
    emit(prefix, width);
    if next < 4096 && next == 1 << width {
        width += 1;
    }
    emit(end, width);
    emit(0, 7);
    for part in packed.chunks(255) {
        out.push(part.len() as u8);
        out.extend_from_slice(part);
    }
    out.push(0);
}
