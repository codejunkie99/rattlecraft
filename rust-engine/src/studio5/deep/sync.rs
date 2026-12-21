//! Keeps the forms of a layer equal: native channels, float pixels and the 8-bit image.
//!
//! Many commands know only `Layer.pixels`. The deep area keeps the 8-bit image that belongs
//! to the deep pixels of each layer. When the image in the document is different, the
//! difference shows what the command did, and the deep pixels follow:
//!
//! 1. Geometry: a flip, a turn by 90 degrees, a crop or a larger canvas moves the deep
//!    pixels in the same way.
//! 2. Tone: when each old value of a channel became one new value, the command applied a
//!    curve. The same curve, interpolated, changes the deep values.
//! 3. Paint: a color that covers different old colors replaces the deep pixels.
//! 4. All other changes add the 8-bit difference to the deep value.
//!
//! A pixel that did not change keeps its deep value. The result depends only on the last
//! stored version and on the current 8-bit image, so the number of calls has no effect.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use super::geometry::{self, Geometry};
use super::native::{Conversion, Ink, InkTable, NativeBuffer, Samples, Space};
use super::palette::Matcher;
use super::pixels::{Planes, Transfer, decode, encode, from8, linear_to_8, quantize, round8, rows_per_task};
use super::{DeepBuffer, State, depth_of, space_of};
use crate::rt_core::color::BitDepth;
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// The pixels of one layer in all forms.
#[derive(Clone)]
pub(super) struct Version {
    /// The 8-bit image for the canvas.
    pub copy: Arc<Surface>,
    /// `None` means that the 8-bit image has the exact values.
    pub deep: Option<DeepBuffer>,
    /// `None` in an RGB document.
    pub native: Option<NativeBuffer>,
    pub depth: BitDepth,
}

/// The color tools for the current mode of a document.
pub(super) struct Tools {
    space: Space,
    depth: BitDepth,
    inks: Option<InkTable>,
    palette: Option<Matcher>,
}

impl Tools {
    pub fn of(session: &StudioSession) -> Self {
        let space = space_of(session);
        let palette = (space == Space::Indexed).then(|| Matcher::new(&super::palette_of(session)));
        Self::new(space, depth_of(session), super::inks_of(session), palette)
    }

    pub fn new(space: Space, depth: BitDepth, inks: &[Ink], palette: Option<Matcher>) -> Self {
        Self { space, depth, inks: (space == Space::Gray && !inks.is_empty()).then(|| InkTable::new(inks)), palette }
    }

    pub fn conversion<'a>(&'a self, session: &'a StudioSession) -> Conversion<'a> {
        Conversion { session, space: self.space, depth: self.depth, inks: self.inks.as_ref(), palette: self.palette.as_ref() }
    }
}

/// Everything that the result of a conversion depends on, except the pixels.
#[derive(Clone, PartialEq)]
struct Look {
    space: Space,
    depth: BitDepth,
    inks: Vec<Ink>,
    palette: Vec<[u8; 3]>,
    /// The stored forms of the layer. The cache holds them, so an address stays unique.
    stored: (usize, usize),
}

#[derive(Clone)]
struct Cached {
    look: Look,
    _stored: (Option<DeepBuffer>, Option<Arc<Surface>>),
    /// The 8-bit image of the document at the time of the computation.
    seen: Arc<Surface>,
    version: Version,
    /// The float form of an 8-bit image.
    wide: Option<DeepBuffer>,
}

/// Results for layers that changed after the last [`sync`]. An undo step does not need them.
#[derive(Default)]
pub(super) struct Cache(Mutex<HashMap<u32, Cached>>);

impl Clone for Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Cache {
    fn get(&self, id: u32) -> Option<Cached> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
    }

    fn put(&self, id: u32, entry: Cached) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(id, entry);
    }

    fn remove(&self, id: u32) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }

    /// Keeps a float buffer when all cached float buffers use at most 256 MiB.
    fn put_wide(&self, id: u32, copy: &Arc<Surface>, wide: &DeepBuffer) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let used: usize = map.values().filter_map(|c| c.wide.as_ref()).map(|w| w.rgba.len() * 4).sum();
        if used + wide.rgba.len() * 4 <= 256 << 20
            && let Some(c) = map.get_mut(&id)
            && Arc::ptr_eq(&c.version.copy, copy)
        {
            c.wide = Some(wide.clone());
        }
    }
}

pub(super) fn same(a: &Surface, b: &Surface) -> bool {
    const PART: usize = 1 << 18;
    a.w == b.w && a.h == b.h && a.data.len() == b.data.len() && a.data.par_chunks(PART).zip(b.data.par_chunks(PART)).all(|(x, y)| x == y)
}

/// The positions of all pixels that are different, in ascending order.
fn differences(a: &Surface, b: &Surface) -> Vec<u32> {
    let len = (a.w as usize * 4).max(4);
    let rows: Vec<Vec<u32>> = a
        .data
        .par_chunks(len)
        .zip(b.data.par_chunks(len))
        .with_min_len(rows_per_task(a.w as usize))
        .enumerate()
        .map(|(y, (p, q))| {
            if p == q {
                return Vec::new();
            }
            let first = (y * len / 4) as u32;
            p.chunks_exact(4).zip(q.chunks_exact(4)).enumerate().filter(|(_, (p, q))| p != q).map(|(x, _)| first + x as u32).collect()
        })
        .collect();
    rows.concat()
}

/// Calls `f` with the list position and the `n` values of each listed pixel. The list is in
/// ascending order, so the image divides into bands for parallel work.
fn scatter<T: Send>(target: &mut [T], n: usize, at: &[u32], f: impl Fn(usize, &mut [T]) + Sync) {
    const BAND: usize = 1 << 16;
    target.par_chunks_mut(BAND * n).enumerate().for_each(|(band, part)| {
        let first = band * BAND;
        let start = at.partition_point(|&i| (i as usize) < first);
        for (k, &i) in at.iter().enumerate().skip(start) {
            let j = i as usize - first;
            if j >= BAND {
                break;
            }
            f(k, &mut part[j * n..(j + 1) * n]);
        }
    });
}

/// Builds a list of 4 values for each listed pixel.
fn gather(at: &[u32], f: impl Fn(usize) -> [f32; 4] + Sync) -> Planes {
    let mut p = Planes::new(at.len(), 1, 4);
    p.data.par_chunks_mut(4 << 12).zip(at.par_chunks(1 << 12)).for_each(|(out, at)| {
        for (o, &i) in out.chunks_exact_mut(4).zip(at) {
            o.copy_from_slice(&f(i as usize));
        }
    });
    p
}

#[inline]
fn px<T: Copy>(data: &[T], i: usize) -> [T; 4] {
    [data[i * 4], data[i * 4 + 1], data[i * 4 + 2], data[i * 4 + 3]]
}

impl Version {
    /// All forms of an 8-bit image.
    pub fn from_surface(conv: &Conversion, s: &Surface) -> Result<Self, String> {
        if conv.space == Space::Rgb {
            return Ok(Self { copy: Arc::new(s.clone()), deep: None, native: None, depth: conv.depth });
        }
        let rgba = DeepBuffer::from_surface_as(s, Transfer::of(conv.depth)).into();
        Ok(Self::from_native(conv, NativeBuffer::from_planes(&conv.to_native(&rgba)?, conv.space, conv.depth)))
    }

    /// All forms of native channels.
    pub fn from_native(conv: &Conversion, native: NativeBuffer) -> Self {
        let t = Transfer::of(conv.depth);
        let rgba = DeepBuffer { w: native.w, h: native.h, rgba: Arc::new(conv.to_rgba(&native.to_planes()).data) };
        let copy = Arc::new(rgba.to_surface(t));
        Self { copy, deep: (conv.depth != BitDepth::U8).then_some(rgba), native: Some(native), depth: conv.depth }
    }

    /// All forms of float pixels. `before` is the version that the pixels replace. Its native
    /// channels stay where the color did not change.
    pub fn from_deep(conv: &Conversion, before: Option<Version>, buffer: DeepBuffer) -> Result<Self, String> {
        let t = Transfer::of(conv.depth);
        if conv.space == Space::Rgb {
            let buffer = quantized(buffer, conv.depth);
            let copy = buffer.to_surface(t);
            let exact =
                conv.depth == BitDepth::U8 || buffer.rgba.par_chunks(1 << 16).zip(copy.data.par_chunks(1 << 16)).all(|(d, c)| is_exact(d, c, t));
            return Ok(Self { copy: Arc::new(copy), deep: (!exact).then_some(buffer), native: None, depth: conv.depth });
        }
        let image = buffer.to_surface(t);
        let fresh = |b: DeepBuffer| Ok(Self::from_native(conv, NativeBuffer::from_planes(&conv.to_native(&b.into())?, conv.space, conv.depth)));
        let Some(mut v) = before.map(|v| v.adapt(conv)).filter(|v| v.native.is_some()) else { return fresh(buffer) };
        let moved = (v.copy.w, v.copy.h) != (image.w, image.h) || differences(&v.copy, &image).len() * 4 > image.data.len() / 4;
        if moved && let Some(g) = geometry::detect(&v.copy, &image) {
            v = v.moved(g, (image.w, image.h));
        }
        if (v.copy.w, v.copy.h) != (image.w, image.h) {
            return fresh(buffer);
        }
        let at: Vec<u32> = match &v.deep {
            Some(d) => {
                (0..image.data.len() as u32 / 4).into_par_iter().filter(|&i| px(&d.rgba, i as usize) != px(&buffer.rgba, i as usize)).collect()
            }
            None => differences(&v.copy, &image),
        };
        let values = gather(&at, |i| px(&buffer.rgba, i));
        v.renew(conv, &at, values)?;
        Ok(v)
    }

    fn fits(&self, space: Space, depth: BitDepth) -> bool {
        self.depth == depth && self.native.as_ref().map_or(Space::Rgb, |n| n.space) == space
    }

    /// The same pixels for another depth or mode of the document. Commands of this area
    /// convert complete documents. This function helps when other code only changed a field
    /// of the session.
    fn adapt(&self, conv: &Conversion) -> Self {
        let mut v = self.clone();
        if v.native.as_ref().is_some_and(|n| n.space != conv.space) {
            v.native = None;
        }
        if v.depth != conv.depth {
            let (a, b) = (Transfer::of(v.depth), Transfer::of(conv.depth));
            v.native = v.native.map(|n| native_at_depth(&n, conv.depth, conv.inks.is_some()));
            v.deep = match v.deep {
                Some(d) if conv.depth != BitDepth::U8 => Some(quantized(retransfer(&d, a, b), conv.depth)),
                _ => None,
            };
            v.depth = conv.depth;
        }
        if v.native.is_some() && v.deep.is_none() && conv.depth != BitDepth::U8 {
            v.deep = Some(DeepBuffer::from_surface_as(&v.copy, Transfer::of(conv.depth)));
        }
        v
    }

    /// Moves all forms in the same way.
    fn moved(&self, g: Geometry, to: (u32, u32)) -> Self {
        let from = (self.copy.w, self.copy.h);
        let copy = super::pixels::surface(to.0, to.1, geometry::remap(&self.copy.data, 4, from, to, g));
        let deep = self.deep.as_ref().map(|d| DeepBuffer { w: to.0, h: to.1, rgba: Arc::new(geometry::remap(&d.rgba, 4, from, to, g)) });
        let native = self.native.as_ref().map(|n| {
            let s = n.stride();
            let samples = match &n.samples {
                Samples::U8(v) => Samples::U8(Arc::new(geometry::remap(v, s, from, to, g))),
                Samples::U16(v) => Samples::U16(Arc::new(geometry::remap(v, s, from, to, g))),
                Samples::F32(v) => Samples::F32(Arc::new(geometry::remap(v, s, from, to, g))),
            };
            NativeBuffer { w: to.0, h: to.1, space: n.space, samples }
        });
        Self { copy: Arc::new(copy), deep, native, depth: self.depth }
    }

    /// Follows an 8-bit command from the image of this version to `now`.
    fn follow(&self, conv: &Conversion, now: &Surface) -> Result<Self, String> {
        let mut v = self.adapt(conv);
        if v.native.is_none() && conv.space != Space::Rgb {
            // The mode changed without a conversion. The best source is the deep pixels.
            let pixels = v.pixels();
            v = Self::from_deep(conv, None, pixels)?;
        }
        let resized = (v.copy.w, v.copy.h) != (now.w, now.h);
        let mut at = if resized { Vec::new() } else { differences(&v.copy, now) };
        if (resized || at.len() * 4 > now.data.len() / 4)
            && let Some(g) = geometry::detect(&v.copy, now)
        {
            v = v.moved(g, (now.w, now.h));
            at = differences(&v.copy, now);
        } else if resized {
            return Self::from_surface(conv, now);
        }
        if at.is_empty() {
            return Ok(v);
        }
        let t = Transfer::of(conv.depth);
        let values = match &v.deep {
            Some(d) => {
                let (list, values) = carry(&v.copy, now, d, at, conv.depth);
                at = list;
                values
            }
            None if conv.space == Space::Rgb => return Self::from_surface(conv, now),
            None => gather(&at, |i| {
                let p = px(&now.data, i);
                [from8(p[0], t), from8(p[1], t), from8(p[2], t), p[3] as f32 / 255.0]
            }),
        };
        v.renew(conv, &at, values)?;
        Ok(v)
    }

    /// Puts new RGBA values at the listed pixels in all forms.
    fn renew(&mut self, conv: &Conversion, at: &[u32], mut values: Planes) -> Result<(), String> {
        if at.is_empty() {
            return Ok(());
        }
        let t = Transfer::of(conv.depth);
        if let Some(native) = &mut self.native {
            let mut codes = NativeBuffer::from_planes(&conv.to_native(&values)?, conv.space, conv.depth);
            // A change of only the alpha channel must not convert the color again.
            let (deep, copy) = (&self.deep, &self.copy);
            let same_color = |k: usize| {
                let i = at[k] as usize;
                let new = px(&values.data, k);
                match deep {
                    Some(d) => px(&d.rgba, i)[..3] == new[..3],
                    None => px(&copy.data, i)[..3] == [round8(new[0]), round8(new[1]), round8(new[2])],
                }
            };
            fn put<T: Copy + Send + Sync>(
                codes: &mut Arc<Vec<T>>,
                all: &mut Arc<Vec<T>>,
                n: usize,
                at: &[u32],
                same_color: impl Fn(usize) -> bool + Sync,
            ) {
                let old = all.as_ref();
                Arc::make_mut(codes).par_chunks_mut(n << 12).enumerate().for_each(|(part, c)| {
                    for (j, c) in c.chunks_exact_mut(n).enumerate() {
                        let k = (part << 12) + j;
                        if same_color(k) {
                            let i = at[k] as usize * n;
                            c[..n - 1].copy_from_slice(&old[i..i + n - 1]);
                        }
                    }
                });
                let codes = codes.as_ref();
                scatter(Arc::make_mut(all).as_mut_slice(), n, at, |k, o| o.copy_from_slice(&codes[k * n..(k + 1) * n]));
            }
            let n = native.stride();
            match (&mut codes.samples, &mut native.samples) {
                (Samples::U8(c), Samples::U8(a)) => put(c, a, n, at, same_color),
                (Samples::U16(c), Samples::U16(a)) => put(c, a, n, at, same_color),
                (Samples::F32(c), Samples::F32(a)) => put(c, a, n, at, same_color),
                _ => return Err("The native channels have an unexpected bit depth".into()),
            }
            values = conv.to_rgba(&codes.to_planes());
        }
        if let Some(d) = &mut self.deep {
            let data = &values.data;
            scatter(Arc::make_mut(&mut d.rgba).as_mut_slice(), 4, at, |k, o| o.copy_from_slice(&data[k * 4..k * 4 + 4]));
        }
        let data = &values.data;
        scatter(&mut Arc::make_mut(&mut self.copy).data, 4, at, |k, o| {
            let v = px(data, k);
            let to8 = |v: f32| if t == Transfer::Linear { linear_to_8(v) } else { round8(v) };
            o.copy_from_slice(&[to8(v[0]), to8(v[1]), to8(v[2]), round8(v[3])]);
        });
        Ok(())
    }

    /// The float pixels in the transfer curve of the document.
    pub fn pixels(&self) -> DeepBuffer {
        match &self.deep {
            Some(d) => d.clone(),
            None => DeepBuffer::from_surface_as(&self.copy, Transfer::of(self.depth)),
        }
    }
}

/// True when the values are exactly the values of the 8-bit image.
fn is_exact(deep: &[f32], copy: &[u8], t: Transfer) -> bool {
    deep.chunks_exact(4).zip(copy.chunks_exact(4)).all(|(d, c)| (0..3).all(|i| d[i] == from8(c[i], t)) && d[3] == c[3] as f32 / 255.0)
}

/// Puts all values on the grid of the depth. The buffer stays shared when it is on the grid.
pub(super) fn quantized(b: DeepBuffer, depth: BitDepth) -> DeepBuffer {
    if b.rgba.par_chunks(1 << 14).all(|c| c.iter().all(|&v| quantize(v, depth) == v)) {
        return b;
    }
    let mut rgba = b.rgba;
    Arc::make_mut(&mut rgba).par_chunks_mut(1 << 14).for_each(|c| c.iter_mut().for_each(|v| *v = quantize(*v, depth)));
    DeepBuffer { rgba, ..b }
}

/// Changes the transfer curve of the color channels.
pub(super) fn retransfer(b: &DeepBuffer, from: Transfer, to: Transfer) -> DeepBuffer {
    if from == to {
        return b.clone();
    }
    let f = if to == Transfer::Linear { decode } else { encode };
    let mut rgba = b.rgba.as_ref().clone();
    rgba.par_chunks_mut(4 << 12).for_each(|c| {
        for p in c.chunks_exact_mut(4) {
            p[..3].iter_mut().for_each(|v| *v = f(*v));
        }
    });
    DeepBuffer { w: b.w, h: b.h, rgba: Arc::new(rgba) }
}

/// Native channels at another depth. Gray follows the transfer curve of the document, so a
/// 32-bit document stores linear light. The gray channel of a duotone is always encoded.
pub(super) fn native_at_depth(n: &NativeBuffer, depth: BitDepth, duotone: bool) -> NativeBuffer {
    let (a, b) = (Transfer::of(n.samples.depth()), Transfer::of(depth));
    if n.space != Space::Gray || duotone || a == b {
        return n.with_depth(depth);
    }
    let f = if b == Transfer::Linear { decode } else { encode };
    let mut p = n.to_planes();
    p.for_rows(|_, row| row.chunks_exact_mut(2).for_each(|v| v[0] = f(v[0])));
    NativeBuffer::from_planes(&p, n.space, depth)
}

// ---------------------------------------------------------------------------------------
// The effect of an 8-bit command on deep values

/// The smallest and the largest new value for each old value of each channel.
#[derive(Clone)]
struct Spread {
    low: [[u8; 256]; 4],
    high: [[u8; 256]; 4],
}

impl Spread {
    const EMPTY: Self = Self { low: [[255; 256]; 4], high: [[0; 256]; 4] };

    fn add(&mut self, old: &[u8], new: &[u8]) {
        for c in 0..4 {
            let o = old[c] as usize;
            self.low[c][o] = self.low[c][o].min(new[c]);
            self.high[c][o] = self.high[c][o].max(new[c]);
        }
    }

    fn merge(mut self, other: &Self) -> Self {
        for c in 0..4 {
            for o in 0..256 {
                self.low[c][o] = self.low[c][o].min(other.low[c][o]);
                self.high[c][o] = self.high[c][o].max(other.high[c][o]);
            }
        }
        self
    }

    fn of_pixels(old: &[u8], new: &[u8], at: &[u32]) -> Self {
        at.par_chunks(1 << 14)
            .map(|at| {
                let mut s = Self::EMPTY;
                at.iter().map(|&i| i as usize * 4).for_each(|i| s.add(&old[i..i + 4], &new[i..i + 4]));
                s
            })
            .reduce(|| Self::EMPTY, |a, b| a.merge(&b))
    }

    fn of_image(old: &[u8], new: &[u8]) -> Self {
        old.par_chunks(1 << 16)
            .zip(new.par_chunks(1 << 16))
            .map(|(o, n)| {
                let mut s = Self::EMPTY;
                o.chunks_exact(4).zip(n.chunks_exact(4)).for_each(|(o, n)| s.add(o, n));
                s
            })
            .reduce(|| Self::EMPTY, |a, b| a.merge(&b))
    }

    /// The tone curve of a channel. `None` when one old value has more than one new value.
    fn curve(&self, ch: usize) -> Option<Curve> {
        let (low, high) = (&self.low[ch], &self.high[ch]);
        let used: Vec<usize> = (0..256).filter(|&o| low[o] <= high[o]).collect();
        if used.iter().any(|&o| low[o] != high[o]) {
            return None;
        }
        let slope = |a: usize, b: usize| (low[b] as f32 - low[a] as f32) / (b as f32 - a as f32);
        let mut c = Curve { slopes: [(1.0, 1.0); 256], identity: used.iter().all(|&o| low[o] as usize == o) };
        for (k, &o) in used.iter().enumerate() {
            let down = (k > 0).then(|| slope(used[k - 1], o));
            let up = used.get(k + 1).map(|&n| slope(o, n));
            // One level gives no slope. Then the difference moves all deep values equally.
            c.slopes[o] = (down.or(up).unwrap_or(1.0), up.or(down).unwrap_or(1.0));
        }
        Some(c)
    }
}

/// The slope of a tone curve below and above each 8-bit level.
struct Curve {
    slopes: [(f32, f32); 256],
    /// The command did not change this channel.
    identity: bool,
}

/// Largest distance from an 8-bit level to a deep value that rounds to this level. The value
/// 128/257 is the last 16-bit step before the next level.
const HALF: f32 = 0.4985;

impl Curve {
    /// The new value in 8-bit units for an old value `e` near the level `old`.
    fn apply(&self, old: u8, new: u8, e: f32) -> f32 {
        let x = e - old as f32;
        let (down, up) = self.slopes[old as usize];
        // Rounding to 8 bits changes a slope by less than 1. A larger step is an edge of the
        // curve, for example in a posterize command. The deep value must not smooth it.
        if (up - down).abs() <= 1.5 && (x.abs() <= 0.5 || (up >= 0.0 && down >= 0.0)) {
            new as f32 + x * if x > 0.0 { up } else { down }
        } else {
            let gentle = if up.abs() < down.abs() { up } else { down };
            new as f32 + (x.clamp(-HALF, HALF) * gentle).clamp(-HALF, HALF)
        }
    }
}

/// Finds colors that a command painted over different old colors. The list has at most 8.
fn paint_colors(old: &[u8], new: &[u8], at: &[u32]) -> Vec<[u8; 4]> {
    const SAMPLES: usize = 4096;
    let step = at.len().div_ceil(SAMPLES).max(1);
    let mut seen: Vec<([u8; 4], [u8; 4])> = at.iter().step_by(step).map(|&i| (px(new, i as usize), px(old, i as usize))).collect();
    seen.sort_unstable();
    let enough = (seen.len() / 20).max(4);
    let mut found = Vec::new();
    for group in seen.chunk_by(|a, b| a.0 == b.0) {
        // The group is in the order of the old colors, so different ends show different colors.
        if group.len() >= enough && group[0].1[..3] != group[group.len() - 1].1[..3] {
            found.push((group.len(), group[0].0));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    found.into_iter().take(8).map(|f| f.1).collect()
}

/// The new deep values after an 8-bit change at the pixels `at`. The function returns a longer
/// list when the command changed the tone of the complete layer: then the values between two
/// 8-bit levels change even where the 8-bit value did not.
fn carry(old: &Surface, now: &Surface, deep: &DeepBuffer, at: Vec<u32>, depth: BitDepth) -> (Vec<u32>, Planes) {
    let t = Transfer::of(depth);
    let (o8, n8) = (&old.data, &now.data);
    let mut at = at;
    let spread = Spread::of_pixels(o8, n8, &at);
    let mut curves: [Option<Curve>; 4] = std::array::from_fn(|c| spread.curve(c));
    let mut whole_layer = false;
    if curves.iter().all(Option::is_some) {
        let all = Spread::of_image(o8, n8);
        let complete: [Option<Curve>; 4] = std::array::from_fn(|c| all.curve(c));
        if complete.iter().all(Option::is_some) {
            curves = complete;
            whole_layer = true;
            at = (0..(o8.len() / 4) as u32).collect();
        }
    }
    let paint = if curves.iter().all(Option::is_some) { Vec::new() } else { paint_colors(o8, n8, &at) };
    let values = gather(&at, |i| {
        let (o, n, d) = (px(o8, i), px(n8, i), px(&deep.rgba, i));
        // A transparent pixel has no visible color, so its old deep color means nothing.
        let direct = (o[3] == 0 && n[3] != 0) || paint.contains(&n);
        std::array::from_fn(|c| {
            let keep = curves[c].as_ref().is_some_and(|curve| curve.identity) || !whole_layer;
            if keep && o[c] == n[c] && o[3] != 0 {
                return d[c];
            }
            let linear = t == Transfer::Linear && c < 3;
            let exact = if c < 3 { from8(n[c], t) } else { n[3] as f32 / 255.0 };
            if direct {
                return exact;
            }
            let e = if linear { encode(d[c]) } else { d[c] } * 255.0;
            let outside = (e - o[c] as f32).abs() > 0.5;
            let v = match &curves[c] {
                Some(curve) => curve.apply(o[c], n[c], e),
                None if n[c] == 0 || n[c] == 255 || outside => return exact,
                None => n[c] as f32 + (e - o[c] as f32).clamp(-HALF, HALF),
            } / 255.0;
            quantize(if linear { decode(v) } else { v.clamp(0.0, 1.0) }, depth)
        })
    });
    (at, values)
}

// ---------------------------------------------------------------------------------------
// Access for commands and other areas

fn pixel_layer(session: &StudioSession, id: u32) -> Option<&Layer> {
    let layer = session.doc.layers.iter().find(|l| l.id == id && l.has_pixels)?;
    let s = &layer.pixels;
    (s.w > 0 && s.h > 0 && s.data.len() == s.w as usize * s.h as usize * 4).then_some(layer)
}

impl State {
    /// The stored version of a layer. `now` is the image in the document.
    fn stored(&self, id: u32, now: &Surface, depth: BitDepth) -> Option<Version> {
        match (self.links.get(&id), self.layers.get(&id)) {
            (Some(v), Some(d)) if v.deep.as_ref().is_some_and(|own| Arc::ptr_eq(&own.rgba, &d.rgba)) => Some(v.clone()),
            (Some(v), None) if v.deep.is_none() => Some(v.clone()),
            // A command that duplicates a layer copies only this map. The two layers then share one buffer, so the
            // native channels of the original are also correct for the copy.
            (None, Some(d)) if self.owner(d).is_some() => self.owner(d).cloned(),
            (_, Some(d)) if d.check().is_ok() => {
                // Other code put this buffer into the map. Its 8-bit image can use another
                // rounding, so a difference of one level is not a change.
                let mut copy = d.to_surface(Transfer::of(depth));
                if (copy.w, copy.h) == (now.w, now.h) {
                    copy.data.par_chunks_mut(1 << 16).zip(now.data.par_chunks(1 << 16)).for_each(|(c, n)| {
                        c.iter_mut().zip(n).filter(|(c, n)| c.abs_diff(**n) <= 1).for_each(|(c, n)| *c = *n);
                    });
                }
                Some(Version { copy: Arc::new(copy), deep: Some(d.clone()), native: None, depth })
            }
            _ => None,
        }
    }

    /// The stored version that has exactly this float buffer.
    fn owner(&self, d: &DeepBuffer) -> Option<&Version> {
        self.links.values().find(|v| v.deep.as_ref().is_some_and(|own| Arc::ptr_eq(&own.rgba, &d.rgba)))
    }

    /// The stored version of another layer with the same image. A duplicate of a layer gets
    /// a new id, but it must keep the deep pixels.
    fn twin(&self, now: &Surface) -> Option<Version> {
        let mut ids: Vec<&u32> = self.links.keys().collect();
        ids.sort_unstable();
        ids.into_iter().map(|id| &self.links[id]).find(|v| same(&v.copy, now)).cloned()
    }
}

/// The current version of a layer. The function does not change the document.
pub(super) fn current(session: &StudioSession, id: u32) -> Result<Option<Version>, String> {
    let Some(layer) = pixel_layer(session, id) else { return Ok(None) };
    let now = &layer.pixels;
    let state = &session.v5.deep;
    let (space, depth) = (space_of(session), depth_of(session));
    let (link, deep) = (state.links.get(&id), state.layers.get(&id));
    if let (Some(v), Some(d)) = (link, deep)
        && v.fits(space, depth)
        && v.deep.as_ref().is_some_and(|own| Arc::ptr_eq(&own.rgba, &d.rgba))
        && same(&v.copy, now)
    {
        return Ok(Some(v.clone()));
    }
    let look = Look {
        space,
        depth,
        inks: super::inks_of(session).to_vec(),
        palette: if space == Space::Indexed { super::palette_of(session) } else { Vec::new() },
        stored: (deep.map_or(0, |d| Arc::as_ptr(&d.rgba) as usize), link.map_or(0, |v| Arc::as_ptr(&v.copy) as usize)),
    };
    if let Some(c) = state.cache.get(id)
        && c.look == look
        && same(&c.seen, now)
    {
        return Ok(Some(c.version));
    }
    let base = state.stored(id, now, depth).or_else(|| state.twin(now));
    if let Some(v) = &base
        && v.fits(space, depth)
        && same(&v.copy, now)
    {
        return Ok(base);
    }
    let tools = Tools::of(session);
    let conv = tools.conversion(session);
    let version = match (&base, link) {
        // A tool stored its own float pixels. The pixels that it did not change keep their native channels.
        (Some(v), Some(old)) if v.native.is_none() && old.native.is_some() && old.fits(space, depth) => {
            let next = Version::from_deep(&conv, Some(old.clone()), v.pixels())?;
            if same(&v.copy, now) { next } else { next.follow(&conv, now)? }
        }
        (Some(v), _) => v.follow(&conv, now)?,
        (None, _) => Version::from_surface(&conv, now)?,
    };
    let seen = if same(&version.copy, now) { version.copy.clone() } else { Arc::new(now.clone()) };
    let hold = (deep.cloned(), link.map(|v| v.copy.clone()));
    state.cache.put(id, Cached { look, _stored: hold, seen, version: version.clone(), wide: None });
    Ok(Some(version))
}

/// The float pixels of a layer in the transfer curve of the document.
///
/// The result is `None` in an 8-bit document, for a layer without pixels, and for an unknown
/// id. Then `Layer.pixels` has the exact values. The function is fast when no command
/// changed the layer: it compares the 8-bit image and returns the shared buffer.
pub fn resolve(session: &StudioSession, layer_id: u32) -> Option<DeepBuffer> {
    if depth_of(session) == BitDepth::U8 {
        return None;
    }
    let v = current(session, layer_id).ok()??;
    if v.deep.is_some() {
        return v.deep;
    }
    let cache = &session.v5.deep.cache;
    if let Some(c) = cache.get(layer_id)
        && Arc::ptr_eq(&c.version.copy, &v.copy)
        && c.wide.is_some()
    {
        return c.wide;
    }
    let wide = v.pixels();
    cache.put_wide(layer_id, &v.copy, &wide);
    Some(wide)
}

/// The native channels of a layer in a gray, CMYK, Lab, indexed, bitmap, duotone or
/// multichannel document. The result is `None` in an RGB document.
pub fn resolve_native(session: &StudioSession, layer_id: u32) -> Option<NativeBuffer> {
    if space_of(session) == Space::Rgb {
        return None;
    }
    current(session, layer_id).ok()??.native
}

fn index_of(session: &StudioSession, id: u32) -> Result<usize, String> {
    session.doc.layers.iter().position(|l| l.id == id && l.has_pixels).ok_or_else(|| format!("The document has no pixel layer with the id {id}"))
}

/// Replaces the pixels of a layer. The buffer can have a new size.
///
/// The function rounds the values to the depth of the document and writes the 8-bit image
/// into `Layer.pixels`. It works in 8-bit documents too. It does not add an undo step: call
/// `push_history` before it.
pub fn store(session: &mut StudioSession, layer_id: u32, buffer: DeepBuffer) -> Result<(), String> {
    buffer.check()?;
    index_of(session, layer_id)?;
    let v = {
        let tools = Tools::of(session);
        let before = if space_of(session) == Space::Rgb { None } else { current(session, layer_id)? };
        Version::from_deep(&tools.conversion(session), before, buffer)?
    };
    commit(session, layer_id, v)
}

/// Replaces the native channels of a layer. The channels must have the color space of the
/// document. Integer gray values are encoded, and floating point gray values are linear.
pub fn store_native(session: &mut StudioSession, layer_id: u32, native: NativeBuffer) -> Result<(), String> {
    native.check()?;
    index_of(session, layer_id)?;
    let space = space_of(session);
    if native.space != space {
        return Err(format!("The document has {space:?} channels, but the buffer has {:?} channels", native.space));
    }
    let v = {
        let tools = Tools::of(session);
        let conv = tools.conversion(session);
        let at_depth = native_at_depth(&native, conv.depth, conv.inks.is_some());
        if space == Space::Rgb {
            let rgba = DeepBuffer { w: native.w, h: native.h, rgba: Arc::new(native.to_planes().data) };
            let rgba = retransfer(&rgba, Transfer::of(native.samples.depth()), Transfer::of(conv.depth));
            Version::from_deep(&conv, None, rgba)?
        } else {
            Version::from_native(&conv, at_depth)
        }
    };
    commit(session, layer_id, v)
}

/// Writes a version into the document and into the state.
pub(super) fn commit(session: &mut StudioSession, id: u32, v: Version) -> Result<(), String> {
    let idx = index_of(session, id)?;
    let layer = &mut session.doc.layers[idx];
    if !same(&layer.pixels, &v.copy) {
        layer.pixels = v.copy.as_ref().clone();
    }
    session.v5.deep.keep(id, v);
    Ok(())
}

impl State {
    pub(super) fn keep(&mut self, id: u32, v: Version) {
        self.cache.remove(id);
        match &v.deep {
            Some(d) => self.layers.insert(id, d.clone()),
            None => self.layers.remove(&id),
        };
        if v.deep.is_some() || v.native.is_some() {
            self.links.insert(id, v);
        } else {
            self.links.remove(&id);
        }
    }
}

/// Stores the current version of all layers.
///
/// Call it after a command that changed `Layer.pixels`. It brings the 8-bit pixels into the
/// colors of the document mode, gives a duplicated layer its own deep pixels, and removes the
/// data of deleted layers. It does nothing in an 8-bit RGB document.
pub fn sync(session: &mut StudioSession) -> Result<(), String> {
    super::follow_undo(session);
    let rgb = space_of(session) == Space::Rgb;
    let empty = |s: &State| s.layers.is_empty() && s.links.is_empty();
    if rgb && session.bit_depth == BitDepth::U8 {
        if !empty(&session.v5.deep) {
            session.v5.deep.clear_pixels();
        }
        return Ok(());
    }
    if rgb && empty(&session.v5.deep) {
        return Ok(());
    }
    let ids: Vec<u32> = session.doc.layers.iter().filter(|l| l.has_pixels).map(|l| l.id).collect();
    let mut done = Vec::with_capacity(ids.len());
    for &id in &ids {
        if let Some(v) = current(session, id)? {
            done.push((id, v));
        }
    }
    for (id, v) in done {
        commit(session, id, v)?;
    }
    let alive: HashSet<u32> = ids.into_iter().collect();
    let state = &mut session.v5.deep;
    state.layers.retain(|id, _| alive.contains(id));
    state.links.retain(|id, _| alive.contains(id));
    Ok(())
}

impl State {
    /// Removes the deep pixels and the native channels of all layers.
    pub(super) fn clear_pixels(&mut self) {
        self.layers.clear();
        self.links.clear();
        self.cache = Cache::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::{ColorMode, Rgba8};
    use crate::rt_core::geom::{Anchor, Rect};
    use crate::studio5::deep::pixels::round16;

    const W: u32 = 700;
    const H: u32 = 8;

    /// 16-bit values that need more than 8 bits: the red channel has a different value in
    /// each column.
    fn gradient(depth: BitDepth) -> DeepBuffer {
        let mut v = Vec::new();
        for y in 0..H {
            for x in 0..W {
                let r = 6000 + x * 73 + y * 500;
                let c = [r, 60000 - x * 41, 20000 + x * 7, 65535].map(|v| v as f32 / 65535.0);
                let t = Transfer::of(depth);
                v.extend(if t == Transfer::Linear { [decode(c[0]), decode(c[1]), decode(c[2]), c[3]] } else { c });
            }
        }
        DeepBuffer::new(W, H, v).unwrap()
    }

    fn session(depth: BitDepth) -> StudioSession {
        let mut s = StudioSession::new_blank("t", W, H, Rgba8::white());
        s.bit_depth = depth;
        if depth != BitDepth::U8 {
            store(&mut s, 1, gradient(depth)).unwrap();
        }
        s
    }

    fn get(s: &StudioSession) -> Vec<f32> {
        resolve(s, 1).unwrap().rgba.to_vec()
    }

    fn levels(v: &[f32]) -> usize {
        let mut l: Vec<u16> = v.iter().step_by(4).map(|v| round16(*v)).collect();
        l.sort_unstable();
        l.dedup();
        l.len()
    }

    /// Applies an 8-bit table to the color channels, as a command without 16-bit support does.
    fn table8(s: &mut StudioSession, f: impl Fn(f32) -> f32) {
        for p in s.doc.layers[0].pixels.data.chunks_exact_mut(4) {
            p[..3].iter_mut().for_each(|v| *v = (f(*v as f32) + 0.5).clamp(0.0, 255.0) as u8);
        }
    }

    #[test]
    fn an_unchanged_layer_returns_the_stored_buffer() {
        assert!(resolve(&session(BitDepth::U8), 1).is_none(), "an 8-bit document has no deep pixels");
        for depth in [BitDepth::U16, BitDepth::F32] {
            let mut s = session(depth);
            let want = gradient(depth);
            assert_eq!(get(&s), *want.rgba);
            let (a, b) = (resolve(&s, 1).unwrap(), resolve(&s, 1).unwrap());
            assert!(Arc::ptr_eq(&a.rgba, &b.rgba) && Arc::ptr_eq(&a.rgba, &s.v5.deep.layers[&1].rgba));
            sync(&mut s).unwrap();
            assert!(Arc::ptr_eq(&a.rgba, &resolve(&s, 1).unwrap().rgba));
            assert_eq!(s.doc.layers[0].pixels.data, want.to_surface(Transfer::of(depth)).data);
            assert!(resolve(&s, 99).is_none());
        }
    }

    #[test]
    fn an_8_bit_edit_changes_only_its_own_pixels() {
        for depth in [BitDepth::U16, BitDepth::F32] {
            let mut s = session(depth);
            let before = get(&s);
            s.doc.layers[0].pixels.set_pixel(5, 3, Rgba8::new(200, 10, 77, 255));
            let after = get(&s);
            let at = (3 * W as usize + 5) * 4;
            for (i, (a, b)) in before.iter().zip(&after).enumerate() {
                assert_eq!(a.to_bits() == b.to_bits(), i / 4 != at / 4 || i % 4 == 3, "value {i}");
            }
            let t = Transfer::of(depth);
            let image = DeepBuffer::new(W, H, after.clone()).unwrap().to_surface(t);
            assert_eq!(image.get_pixel(5, 3), Rgba8::new(200, 10, 77, 255));
            // More calls and a store of the result do not change it.
            assert_eq!(get(&s), after);
            sync(&mut s).unwrap();
            assert_eq!(get(&s), after);
        }
    }

    #[test]
    fn an_edit_that_goes_back_restores_the_exact_values() {
        let mut s = session(BitDepth::U16);
        let (before, old) = (get(&s), s.doc.layers[0].pixels.clone());
        table8(&mut s, |v| v * 0.5);
        assert_ne!(get(&s), before);
        s.doc.layers[0].pixels = old;
        assert_eq!(get(&s), before);
    }

    #[test]
    fn an_8_bit_tone_command_keeps_the_levels_between_8_bit_steps() {
        let mut s = session(BitDepth::U16);
        let before = get(&s);
        assert!(levels(&before) > 700);
        // A shift is exact.
        table8(&mut s, |v| v + 7.0);
        for (a, b) in before.chunks_exact(4).zip(get(&s).chunks_exact(4)) {
            for c in 0..3 {
                assert_eq!(round16(b[c]) as u32, round16(a[c]) as u32 + 7 * 257);
            }
        }
        // Two more tone commands. The result follows the exact curve.
        sync(&mut s).unwrap();
        table8(&mut s, |v| v * 1.37 - 20.0);
        sync(&mut s).unwrap();
        table8(&mut s, |v| 255.0 * (v / 255.0).powf(0.8));
        let after = get(&s);
        assert!(levels(&after) > 500, "{}", levels(&after));
        let mut last = -1.0;
        for (a, b) in before.chunks_exact(4).zip(after.chunks_exact(4)).take(W as usize) {
            let exact = (((a[0] * 255.0 + 7.0) * 1.37 - 20.0) / 255.0).clamp(0.0, 1.0).powf(0.8);
            assert!((b[0] - exact).abs() < 1.5 / 255.0, "{} instead of {exact}", b[0]);
            assert!(b[0] >= last, "the gradient must stay monotone");
            last = b[0];
        }
    }

    #[test]
    fn invert_is_exact_and_posterize_stays_flat() {
        let mut s = session(BitDepth::U16);
        let before = get(&s);
        table8(&mut s, |v| 255.0 - v);
        for (a, b) in before.chunks_exact(4).zip(get(&s).chunks_exact(4)) {
            assert_eq!(round16(b[0]), 65535 - round16(a[0]));
        }
        let mut s = session(BitDepth::U16);
        table8(&mut s, |v| (v / 64.0).floor() * 80.0);
        for v in get(&s).chunks_exact(4) {
            let level = v[0] * 255.0 / 80.0;
            assert!((level - level.round()).abs() * 80.0 < 0.01, "{}", v[0] * 255.0);
        }
    }

    #[test]
    fn paint_covers_the_old_values_and_a_soft_edge_keeps_them() {
        let mut s = session(BitDepth::U16);
        let before = get(&s);
        let color = [30u8, 90, 160];
        for y in 0..H {
            for x in 100..400u32 {
                let a = ((x.min(500 - x) as f32 - 100.0) / 60.0).min(1.0);
                let p = s.doc.layers[0].pixels.get_pixel(x, y);
                let m = |old: u8, new: u8| (old as f32 + (new as f32 - old as f32) * a + 0.5) as u8;
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(m(p.r, color[0]), m(p.g, color[1]), m(p.b, color[2]), 255));
            }
        }
        let after = get(&s);
        for x in 0..W as usize {
            let (a, b) = (&before[x * 4..x * 4 + 3], &after[x * 4..x * 4 + 3]);
            if !(100..400).contains(&x) {
                assert_eq!(a, b);
            } else if (165..335).contains(&x) {
                assert_eq!(b, color.map(|c| quantize(c as f32 / 255.0, BitDepth::U16)));
            }
        }
        let image = DeepBuffer::new(W, H, after).unwrap().to_surface(Transfer::Encoded);
        assert_eq!(image.data, s.doc.layers[0].pixels.data);
    }

    #[test]
    fn deep_pixels_follow_turns_crops_and_a_new_canvas() {
        for space in [ColorMode::Rgb, ColorMode::Cmyk] {
            let mut s = session(BitDepth::U16);
            s.color_mode = space;
            sync(&mut s).unwrap();
            let d = resolve(&s, 1).unwrap();
            let native = resolve_native(&s, 1);
            let old = s.doc.layers[0].pixels.clone();
            let mut flipped = old.clone();
            flipped.flip_h();
            let crop = Rect { x: 33, y: 2, w: 400, h: 5 };
            let cases: Vec<(Surface, Box<dyn Fn(u32, u32) -> (i64, i64)>)> = vec![
                (old.rotate_90_cw(), Box::new(|x, y| (y as i64, H as i64 - 1 - x as i64))),
                (flipped, Box::new(|x, y| (W as i64 - 1 - x as i64, y as i64))),
                (old.crop(crop), Box::new(|x, y| (x as i64 + 33, y as i64 + 2))),
                (old.resize_canvas(W + 40, H + 6, Anchor { ax: 1, ay: 1 }, Rgba8::transparent()), Box::new(|x, y| (x as i64 - 20, y as i64 - 3))),
            ];
            for (image, from) in cases {
                let (w, h) = (image.w, image.h);
                s.doc.layers[0].pixels = image;
                let now = resolve(&s, 1).unwrap();
                assert_eq!((now.w, now.h), (w, h));
                let codes = resolve_native(&s, 1);
                for y in 0..h {
                    for x in 0..w {
                        let (ox, oy) = from(x, y);
                        assert_eq!(now.get(x as i64, y as i64), d.get(ox, oy), "{space:?} {w}x{h} at {x},{y}");
                        if let (Some(a), Some(b)) = (&native, &codes)
                            && ox >= 0
                            && oy >= 0
                            && ox < W as i64
                            && oy < H as i64
                        {
                            let at = |n: &NativeBuffer, x: usize, y: usize| match &n.samples {
                                Samples::U16(v) => v[(y * n.w as usize + x) * 5..][..5].to_vec(),
                                _ => panic!("16-bit channels expected"),
                            };
                            assert_eq!(at(a, ox as usize, oy as usize), at(b, x as usize, y as usize));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_new_image_of_another_size_uses_its_8_bit_values() {
        let mut s = session(BitDepth::U16);
        s.doc.layers[0].pixels = Surface::new(50, 40, Rgba8::new(1, 2, 3, 200));
        let d = resolve(&s, 1).unwrap();
        assert_eq!((d.w, d.h, d.get(7, 7)), (50, 40, [1, 2, 3, 200].map(|v| v as f32 / 255.0)));
        sync(&mut s).unwrap();
        assert!(s.v5.deep.layers.is_empty(), "exact 8-bit values need no deep buffer");
        assert_eq!(resolve(&s, 1).unwrap().get(7, 7), d.get(7, 7));
    }

    #[test]
    fn a_duplicate_keeps_the_deep_pixels_and_a_deleted_layer_frees_them() {
        let mut s = session(BitDepth::U16);
        let want = get(&s);
        let copy = s.doc.layers[0].clone_layer(40);
        s.doc.layers.push(copy);
        assert_eq!(*resolve(&s, 40).unwrap().rgba, want);
        sync(&mut s).unwrap();
        assert_eq!(s.v5.deep.layers.len(), 2);
        assert!(Arc::ptr_eq(&s.v5.deep.layers[&1].rgba, &s.v5.deep.layers[&40].rgba), "the layers share one buffer");
        s.doc.layers.remove(0);
        sync(&mut s).unwrap();
        assert_eq!(s.v5.deep.layers.keys().copied().collect::<Vec<_>>(), [40]);
        assert_eq!(*resolve(&s, 40).unwrap().rgba, want);
        // The original is deleted in the same step.
        let copy = s.doc.layers[0].clone_layer(41);
        s.doc.layers = vec![copy];
        sync(&mut s).unwrap();
        assert_eq!(*resolve(&s, 41).unwrap().rgba, want);
        assert_eq!(s.v5.deep.links.len(), 1);
    }

    #[test]
    fn undo_restores_the_deep_pixels_and_the_mode() {
        let mut s = session(BitDepth::U16);
        sync(&mut s).unwrap();
        let want = get(&s);
        s.push_history("Tone");
        let snapshot = s.v5.clone();
        table8(&mut s, |v| v * 0.2);
        s.bit_depth = BitDepth::U8;
        s.color_mode = ColorMode::Gray;
        sync(&mut s).unwrap();
        assert!(resolve(&s, 1).is_none());
        let after = s.v5.clone();
        s.undo();
        s.v5.restore_from(&snapshot);
        // The mode fields of the session are still old. The area reports the correct mode.
        assert_eq!((depth_of(&s), space_of(&s)), (BitDepth::U16, Space::Rgb));
        assert_eq!(get(&s), want);
        s.redo();
        s.v5.restore_from(&after);
        assert_eq!((depth_of(&s), space_of(&s)), (BitDepth::U8, Space::Gray));
        s.undo();
        s.v5.restore_from(&snapshot);
        sync(&mut s).unwrap();
        assert_eq!((s.bit_depth, s.color_mode), (BitDepth::U16, ColorMode::Rgb));
        assert_eq!(get(&s), want);
        // A session that restores its own fields gives the same result.
        s.bit_depth = BitDepth::U8;
        assert_eq!(depth_of(&s), BitDepth::U8);
    }

    #[test]
    fn values_above_white_stay_in_a_32_bit_document() {
        let mut s = session(BitDepth::F32);
        let mut v = gradient(BitDepth::F32).rgba.to_vec();
        v[0] = 7.5;
        v[4] = 3.0;
        v[9] = -0.25;
        store(&mut s, 1, DeepBuffer::new(W, H, v).unwrap()).unwrap();
        s.doc.layers[0].pixels.set_pixel(1, 0, Rgba8::new(128, 0, 0, 255));
        s.doc.layers[0].pixels.set_pixel(60, 0, Rgba8::new(128, 0, 0, 255));
        let now = get(&s);
        assert_eq!((now[0], now[9]), (7.5, -0.25));
        assert_eq!(now[4], from8(128, Transfer::Linear), "the change of a clipped value replaces it");
        // An 8-bit curve continues above white.
        let mut s = session(BitDepth::F32);
        let mut v = gradient(BitDepth::F32).rgba.to_vec();
        v[0] = decode(2.0);
        v[4] = 1.0;
        store(&mut s, 1, DeepBuffer::new(W, H, v).unwrap()).unwrap();
        table8(&mut s, |v| v - 15.0);
        let now = encode(get(&s)[0]);
        assert!((now - (2.0 - 15.0 / 255.0)).abs() < 0.01, "{now}");
    }

    #[test]
    fn native_ink_does_not_drift() {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            let mut s = session(depth);
            s.color_mode = ColorMode::Cmyk;
            // A separation that the ink formula never makes: black and all three inks.
            let ink = Planes {
                w: W as usize,
                h: H as usize,
                n: 5,
                data: (0..W * H).flat_map(|i| [0.6, 0.5, 0.4 + (i % 90) as f32 / 255.0, 0.2, 1.0]).collect(),
            };
            let native = NativeBuffer::from_planes(&ink, Space::Cmyk, depth);
            store_native(&mut s, 1, native.clone()).unwrap();
            assert_eq!(resolve_native(&s, 1).unwrap(), native);
            for i in 0..5 {
                s.doc.layers[0].pixels.set_pixel(i, 1, Rgba8::new(200, 100, 50, 255));
                s.doc.layers[0].pixels.set_pixel(i, 2, Rgba8::new(200, 100, 50, 90));
                sync(&mut s).unwrap();
            }
            let mut alpha = s.doc.layers[0].pixels.get_pixel(20, 4);
            alpha.a = 77;
            s.doc.layers[0].pixels.set_pixel(20, 4, alpha);
            sync(&mut s).unwrap();
            let now = resolve_native(&s, 1).unwrap();
            for ch in 0..5 {
                let (a, b) = (native.plane_u16(ch), now.plane_u16(ch));
                for (i, (a, b)) in a.iter().zip(&b).enumerate() {
                    let (x, y) = (i % W as usize, i / W as usize);
                    let painted = (x < 5 && (y == 1 || y == 2)) || (x == 20 && y == 4 && ch == 4);
                    assert!(painted || a == b, "{depth:?} channel {ch} at {x},{y}: {a} {b}");
                }
            }
            let one = super::super::pixels::surface(1, 1, vec![200, 100, 50, 255]);
            let press = crate::studio5::color::to_press_cmyk(&s, &one).unwrap();
            let painted: Vec<u8> = (0..4).map(|ch| now.plane_u8(ch)[W as usize]).collect();
            let near = painted.iter().zip(&press).all(|(a, b)| a.abs_diff(*b) <= 1);
            assert!(near, "{depth:?}: the painted color has {painted:?}, the press gives {press:?}");
        }
    }

    #[test]
    fn float_paint_and_a_duplicate_keep_the_inks() {
        for depth in [BitDepth::U16, BitDepth::F32] {
            let mut s = session(depth);
            s.color_mode = ColorMode::Cmyk;
            let ink = Planes {
                w: W as usize,
                h: H as usize,
                n: 5,
                data: (0..W * H).flat_map(|i| [0.6, 0.5, 0.4 + (i % 90) as f32 / 255.0, 0.2, 1.0]).collect(),
            };
            let native = NativeBuffer::from_planes(&ink, Space::Cmyk, depth);
            store_native(&mut s, 1, native.clone()).unwrap();
            // A brush puts its own float pixels into the map and writes the 8-bit copy.
            let mut d = s.v5.deep.layers[&1].clone();
            let painted = W as usize + 3;
            Arc::make_mut(&mut d.rgba)[painted * 4..painted * 4 + 4].copy_from_slice(&[0.5, 0.25, 0.75, 1.0].map(|v| quantize(v, depth)));
            s.doc.layers[0].pixels = d.to_surface(Transfer::of(depth));
            s.v5.deep.layers.insert(1, d);
            sync(&mut s).unwrap();
            let now = resolve_native(&s, 1).unwrap();
            for ch in 0..5 {
                for (i, (a, b)) in native.plane_u16(ch).iter().zip(&now.plane_u16(ch)).enumerate() {
                    assert!(i == painted || a == b, "{depth:?} channel {ch} at {i}: {a} {b}");
                }
            }
            assert_ne!(native.plane_u16(1)[painted], now.plane_u16(1)[painted]);
            // A duplicate that has only the float pixels of the original gets its inks too.
            let copy = s.doc.layers[0].clone_layer(40);
            s.doc.layers.push(copy);
            let d = s.v5.deep.layers[&1].clone();
            s.v5.deep.layers.insert(40, d);
            sync(&mut s).unwrap();
            assert_eq!(resolve_native(&s, 40).unwrap(), now);
        }
    }

    #[test]
    fn a_gray_document_makes_painted_pixels_gray() {
        let mut s = session(BitDepth::U8);
        s.color_mode = ColorMode::Gray;
        s.doc.layers[0].pixels.set_pixel(2, 2, Rgba8::new(0, 255, 0, 255));
        assert_eq!(s.doc.layers[0].pixels.get_pixel(2, 2), Rgba8::new(0, 255, 0, 255));
        sync(&mut s).unwrap();
        assert_eq!(s.doc.layers[0].pixels.get_pixel(2, 2), Rgba8::new(220, 220, 220, 255));
        assert_eq!(resolve_native(&s, 1).unwrap().plane_u8(0)[2 * W as usize + 2], 220);
    }

    #[test]
    fn a_buffer_from_other_code_is_accepted() {
        let mut s = session(BitDepth::U16);
        // Other code can use another rounding for its 8-bit image.
        let d = gradient(BitDepth::U16);
        for (p, v) in s.doc.layers[0].pixels.data.iter_mut().zip(d.rgba.iter()) {
            *p = (v * 255.0) as u8;
        }
        s.v5.deep.layers.insert(1, d.clone());
        assert_eq!(get(&s), *d.rgba);
        sync(&mut s).unwrap();
        assert_eq!(get(&s), *d.rgba);
        // A buffer of a wrong length has no effect.
        s.v5.deep.layers.insert(1, DeepBuffer { w: W, h: H, rgba: Arc::new(vec![0.0; 5]) });
        assert_eq!(resolve(&s, 1).unwrap().rgba.len(), (W * H * 4) as usize);
        sync(&mut s).unwrap();
    }

    #[test]
    fn wrong_input_gives_an_error() {
        let mut s = session(BitDepth::U16);
        let before = (get(&s), s.doc.layers[0].pixels.data.clone());
        assert!(store(&mut s, 9, gradient(BitDepth::U16)).is_err());
        assert!(store(&mut s, 1, DeepBuffer { w: 9, h: 9, rgba: Arc::new(vec![0.0; 3]) }).is_err());
        let gray = NativeBuffer { w: 1, h: 1, space: Space::Gray, samples: Samples::U8(Arc::new(vec![1, 2])) };
        assert!(store_native(&mut s, 1, gray).is_err());
        assert_eq!((get(&s), s.doc.layers[0].pixels.data.clone()), before);
        store(&mut s, 1, DeepBuffer::new(2, 1, vec![f32::NAN, f32::INFINITY, -3.0, 0.5, 9.0, 0.1, 0.2, 1.0]).unwrap()).unwrap();
        assert!(get(&s).iter().all(|v| (0.0..=1.0).contains(v)));
        assert_eq!(s.doc.layers[0].pixels.data[..4], [0, 255, 0, 128]);
    }
}
