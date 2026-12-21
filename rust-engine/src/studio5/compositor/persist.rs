//! The project file blocks of the compositor.
//!
//! The block `compositor.json` has all settings as JSON. Each pattern image has its own block
//! `compositor.pattern.N`: width, height and name length as 32-bit little-endian numbers, the
//! name as UTF-8, and straight RGBA pixels.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::State;
use super::options::{BlendOptions, GlobalLight, MaskOptions};
use super::style::{EffectFill, LayerStyle, PatternFill};
use crate::rt_core::raster::Surface;
use crate::studio5::Chunk;

const MAIN: &str = "compositor.json";
const PATTERN: &str = "compositor.pattern.";
const MAX_SIDE: u32 = 16384;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    // Sorted maps give the same bytes for the same document.
    styles: BTreeMap<u32, LayerStyle>,
    fills: BTreeMap<u32, EffectFill>,
    options: BTreeMap<u32, BlendOptions>,
    masks: BTreeMap<u32, MaskOptions>,
    links: Vec<Vec<u32>>,
    global_light: GlobalLight,
}

/// Calls `f` for each pattern of a state.
fn patterns<'a>(
    styles: impl Iterator<Item = &'a mut LayerStyle>,
    fills: impl Iterator<Item = &'a mut EffectFill>,
    options: impl Iterator<Item = &'a mut BlendOptions>,
    f: &mut dyn FnMut(&mut PatternFill),
) {
    let mut one = |x: &mut EffectFill| {
        if let EffectFill::Pattern(p) = x {
            f(p);
        }
    };
    for s in styles {
        s.overlays.iter_mut().for_each(|o| one(&mut o.fill));
        s.strokes.iter_mut().for_each(|o| one(&mut o.fill));
    }
    fills.for_each(&mut one);
    for o in options {
        if let Some(t) = &mut o.texture {
            f(&mut t.pattern);
        }
    }
}

pub fn save(state: &State) -> Vec<Chunk> {
    let mut saved = Saved {
        styles: state.styles.iter().map(|(k, v)| (*k, v.clone())).collect(),
        fills: state.fills.iter().map(|(k, v)| (*k, v.clone())).collect(),
        options: state.options.iter().map(|(k, v)| (*k, v.clone())).collect(),
        masks: state.masks.iter().map(|(k, v)| (*k, *v)).collect(),
        links: state.links.clone(),
        global_light: state.global_light,
    };
    let empty = saved.styles.is_empty() && saved.fills.is_empty() && saved.options.is_empty() && saved.masks.is_empty();
    if empty && saved.links.is_empty() && saved.global_light == GlobalLight::default() {
        return Vec::new();
    }
    let mut tiles: BTreeMap<String, Arc<Surface>> = BTreeMap::new();
    patterns(saved.styles.values_mut(), saved.fills.values_mut(), saved.options.values_mut(), &mut |p| {
        if let Some(t) = &p.tile {
            tiles.insert(p.name.clone(), t.clone());
        }
    });
    let Ok(json) = serde_json::to_vec(&saved) else { return Vec::new() };
    let mut out = vec![Chunk::new(MAIN, json)];
    for (i, (name, t)) in tiles.iter().enumerate() {
        let mut d = Vec::with_capacity(12 + name.len() + t.data.len());
        for v in [t.w, t.h, name.len() as u32] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(name.as_bytes());
        d.extend_from_slice(&t.data);
        out.push(Chunk::new(format!("{PATTERN}{i}"), d));
    }
    out
}

fn read_pattern(d: &[u8]) -> Option<(String, Surface)> {
    let word = |i: usize| Some(u32::from_le_bytes(d.get(i * 4..i * 4 + 4)?.try_into().ok()?));
    let (w, h, n) = (word(0)?, word(1)?, word(2)? as usize);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let end = 12usize.checked_add(n)?;
    let name = std::str::from_utf8(d.get(12..end)?).ok()?.to_string();
    let px = d.get(end..)?;
    if px.len() as u64 != w as u64 * h as u64 * 4 {
        return None;
    }
    let mut s = Surface::blank(w, h);
    s.data.copy_from_slice(px);
    Some((name, s))
}

/// Reads the blocks. The state does not change if a block is damaged.
pub fn load(state: &mut State, chunks: &[Chunk]) -> Result<(), String> {
    let Some(main) = chunks.iter().find(|c| c.name == MAIN) else { return Ok(()) };
    let mut saved: Saved = serde_json::from_slice(&main.data).map_err(|e| format!("The layer styles are damaged: {e}"))?;
    let mut tiles: HashMap<String, Arc<Surface>> = HashMap::new();
    for c in chunks.iter().filter(|c| c.name.starts_with(PATTERN)) {
        let (name, s) = read_pattern(&c.data).ok_or_else(|| format!("The pattern block {} is damaged", c.name))?;
        tiles.insert(name, Arc::new(s));
    }
    patterns(saved.styles.values_mut(), saved.fills.values_mut(), saved.options.values_mut(), &mut |p| {
        p.tile = tiles.get(&p.name).cloned();
    });
    state.styles = saved.styles.into_iter().collect();
    state.fills = saved.fills.into_iter().collect();
    state.options = saved.options.into_iter().collect();
    state.masks = saved.masks.into_iter().collect();
    state.links = saved.links;
    state.global_light = saved.global_light;
    Ok(())
}
