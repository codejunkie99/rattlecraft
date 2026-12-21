//! The deep pixels and the color mode in the project file.

use std::io::Read;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::codec::png::zlib;
use super::info::Sampler;
use super::native::{Ink, NativeBuffer, Samples, Space};
use super::pixels::{round16, surface};
use super::sync::Version;
use super::{DeepBuffer, Mode, Seen, State, base_mode};
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::geom::MAX_DIM;
use crate::studio5::Chunk;

const SPACES: [Space; 7] = [Space::Rgb, Space::Gray, Space::Cmyk, Space::Cmy, Space::Lab, Space::Indexed, Space::Bitmap];

fn bits(depth: BitDepth) -> u8 {
    match depth {
        BitDepth::U8 => 8,
        BitDepth::U16 => 16,
        _ => 32,
    }
}

fn depth(bits: u64) -> Option<BitDepth> {
    match bits {
        8 => Some(BitDepth::U8),
        16 => Some(BitDepth::U16),
        32 => Some(BitDepth::F32),
        _ => None,
    }
}

/// Stores samples: a header with the size, the space and the depth, then compressed bytes.
/// The bytes are in planes, and each byte is the difference to the byte before it.
fn pack(w: u32, h: u32, space: Space, samples: &Samples) -> Option<Vec<u8>> {
    let size = bits(samples.depth()) as usize / 8;
    let mut raw = vec![0u8; samples.len() * size];
    let count = samples.len().max(1);
    raw.par_chunks_mut(count).enumerate().for_each(|(k, plane)| {
        let mut before = 0u8;
        for (i, o) in plane.iter_mut().enumerate() {
            let b = match samples {
                Samples::U8(v) => v[i],
                Samples::U16(v) => v[i].to_be_bytes()[k],
                Samples::F32(v) => v[i].to_bits().to_be_bytes()[k],
            };
            *o = b.wrapping_sub(before);
            before = b;
        }
    });
    let mut out = vec![1, SPACES.iter().position(|s| *s == space)? as u8, size as u8 * 8];
    out.extend(w.to_le_bytes());
    out.extend(h.to_le_bytes());
    out.extend(zlib(&raw).ok()?);
    Some(out)
}

fn unpack(b: &[u8]) -> Option<NativeBuffer> {
    let head = b.get(..11).filter(|h| h[0] == 1)?;
    let space = *SPACES.get(head[1] as usize)?;
    let size = bits(depth(head[2] as u64)?) as usize / 8;
    let number = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (w, h) = (number(3), number(7));
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return None;
    }
    let count = w as usize * h as usize * (space.colors() + 1);
    // Deflate makes data at most about 1032 times smaller.
    if count * size > b.len().saturating_mul(1100).saturating_add(65536) {
        return None;
    }
    let mut raw = Vec::with_capacity(count * size);
    flate2::read::ZlibDecoder::new(&b[11..]).take((count * size) as u64 + 1).read_to_end(&mut raw).ok()?;
    if raw.len() != count * size {
        return None;
    }
    raw.par_chunks_mut(count).for_each(|p| {
        for i in 1..p.len() {
            p[i] = p[i].wrapping_add(p[i - 1]);
        }
    });
    let samples = match size {
        1 => Samples::U8(Arc::new(raw)),
        2 => Samples::U16(Arc::new((0..count).into_par_iter().map(|i| u16::from_be_bytes([raw[i], raw[count + i]])).collect())),
        _ => Samples::F32(Arc::new(
            (0..count)
                .into_par_iter()
                .map(|i| super::pixels::finite(f32::from_be_bytes([raw[i], raw[count + i], raw[2 * count + i], raw[3 * count + i]])))
                .collect(),
        )),
    };
    Some(NativeBuffer { w, h, space, samples })
}

/// The float pixels in the smallest form without a loss.
fn pack_deep(d: &DeepBuffer) -> Option<Vec<u8>> {
    let whole = d.rgba.par_iter().all(|v| round16(*v) as f32 / 65535.0 == *v);
    let samples = if whole { Samples::U16(Arc::new(d.rgba.par_iter().map(|v| round16(*v)).collect())) } else { Samples::F32(d.rgba.clone()) };
    pack(d.w, d.h, Space::Rgb, &samples)
}

pub(super) fn save(state: &State) -> Vec<Chunk> {
    if state.links.is_empty() && state.mode == Mode::Rgb && state.seen.depth == BitDepth::U8 && state.samplers.is_empty() {
        return Vec::new();
    }
    let inks: Vec<Value> = state.inks.iter().map(|i| json!({"name": i.name, "color": i.color, "curve": i.curve})).collect();
    let head = json!({
        "version": 1,
        "mode": state.mode,
        "space": SPACES.iter().position(|s| *s == state.space),
        "bits": bits(state.seen.depth),
        "palette": state.seen.palette.iter().map(|c| [c.r, c.g, c.b, c.a]).collect::<Vec<_>>(),
        "inks": inks,
        "samplers": state.samplers.iter().map(|s| [s.x, s.y, s.size]).collect::<Vec<_>>(),
    });
    let mut out = vec![Chunk::new("mode", head.to_string().into_bytes())];
    let mut ids: Vec<u32> = state.links.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let v = &state.links[&id];
        let copy = Samples::U8(Arc::new(v.copy.data.clone()));
        let parts = [
            ("layer", v.deep.as_ref().and_then(pack_deep)),
            ("native", v.native.as_ref().and_then(|n| pack(n.w, n.h, n.space, &n.samples))),
            ("copy", pack(v.copy.w, v.copy.h, Space::Rgb, &copy)),
        ];
        out.extend(parts.into_iter().filter_map(|(name, data)| Some(Chunk::new(format!("{name}/{id}"), data?))));
    }
    out
}

pub(super) fn load(state: &mut State, chunks: &[Chunk]) -> Result<(), String> {
    let find = |name: &str| chunks.iter().find(|c| c.name == name).map(|c| c.data.as_slice());
    let Some(head) = find("mode") else { return Ok(()) };
    let bad = || "The color mode in the project file is damaged".to_string();
    let head: Value = serde_json::from_slice(head).map_err(|_| bad())?;
    let list = |key: &str| head.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let mode: Mode = head.get("mode").cloned().and_then(|m| serde_json::from_value(m).ok()).ok_or_else(bad)?;
    let space = head.get("space").and_then(Value::as_u64).and_then(|i| SPACES.get(i as usize)).copied().ok_or_else(bad)?;
    let depth = head.get("bits").and_then(Value::as_u64).and_then(depth).ok_or_else(bad)?;
    let palette: Vec<Rgba8> = list("palette")
        .into_iter()
        .take(256)
        .filter_map(|c| serde_json::from_value::<[u8; 4]>(c).ok())
        .map(|c| Rgba8::new(c[0], c[1], c[2], c[3]))
        .collect();
    let mut inks = Vec::new();
    for i in list("inks").into_iter().take(4) {
        let color: [u8; 3] = i.get("color").cloned().and_then(|c| serde_json::from_value(c).ok()).ok_or_else(bad)?;
        let curve: Vec<(f32, f32)> = i.get("curve").cloned().and_then(|c| serde_json::from_value(c).ok()).ok_or_else(bad)?;
        if curve.len() > 64
            || curve.iter().any(|p| !(0.0..=1.0).contains(&p.0) || !(0.0..=1.0).contains(&p.1))
            || curve.windows(2).any(|w| w[0].0 >= w[1].0)
        {
            return Err(bad());
        }
        inks.push(Ink { name: i.get("name").and_then(Value::as_str).unwrap_or("Ink").chars().take(64).collect(), color, curve });
    }
    if (mode == Mode::Duotone) == inks.is_empty() {
        return Err(bad());
    }
    let samplers = list("samplers")
        .into_iter()
        .take(10)
        .filter_map(|s| serde_json::from_value::<[u32; 3]>(s).ok())
        .map(|s| Sampler { x: s[0], y: s[1], size: s[2].clamp(1, 101) })
        .collect();
    let mut links = std::collections::HashMap::new();
    for c in chunks {
        let Some(id) = c.name.strip_prefix("copy/").and_then(|id| id.parse::<u32>().ok()) else { continue };
        let damaged = || format!("The pixels of layer {id} in the project file are damaged");
        let get = |name: &str| find(&format!("{name}/{id}")).map(|b| unpack(b).ok_or_else(damaged)).transpose();
        let copy = unpack(&c.data).ok_or_else(damaged)?;
        let size = (copy.w, copy.h);
        let Samples::U8(data) = copy.samples else { return Err(damaged()) };
        let deep = get("layer")?.map(|n| DeepBuffer { w: n.w, h: n.h, rgba: Arc::new(n.to_planes().data) });
        let native = get("native")?;
        let fits = deep.as_ref().is_none_or(|d| (d.w, d.h) == size)
            && native.as_ref().is_none_or(|n| (n.w, n.h) == size && n.space == space && n.samples.depth() == depth);
        if copy.space != Space::Rgb || !fits || native.is_none() != (space == Space::Rgb) {
            return Err(damaged());
        }
        let copy = surface(size.0, size.1, data.as_ref().clone());
        links.insert(id, Version { copy: Arc::new(copy), deep, native, depth });
    }
    *state = State { mode, space, inks, samplers, ..State::default() };
    state.seen = Seen { color: base_mode(mode, space), depth, palette };
    for (id, v) in links {
        state.keep(id, v);
    }
    // The session still has the mode of a new document. `mode_of` sees this value and gives the
    // mode of the file, also before the hook after the open step sets the session fields.
    state.undone = (state.seen != Seen::default()).then(Seen::default);
    state.loaded = true;
    Ok(())
}
