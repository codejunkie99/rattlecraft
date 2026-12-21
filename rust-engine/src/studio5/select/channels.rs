//! Channels: saved selections, spot colors, split and merge, Apply Image and Calculations.
//!
//! The channels are in `StudioSession::alpha_channels`. A channel is a mask in document
//! size. A spot channel is a channel with an entry in [`State::spots`](super::State): the
//! mask gives the amount of ink, and the tint gives the color of the ink.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::mask::{self, Combine};
use super::sources;
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgb, blend_rgba8, lerp_u8};
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio_pro3::AlphaChannel;
use crate::studio5::blend::{self, BLEND_MODES};
use crate::studio5::params::Params;

/// Largest number of channels in a document.
const MAX_CHANNELS: usize = 56;
const TINT: Rgba8 = Rgba8 { r: 235, g: 45, b: 75, a: 160 };

/// The names of all blend modes for layers, without the mode for groups.
pub const MODES: &[&str] = &{
    let mut names = [""; BLEND_MODES.len() - 1];
    let mut i = 0;
    while i < names.len() {
        names[i] = BLEND_MODES[i + 1].1;
        i += 1;
    }
    names
};

/// How a selection changes a channel that exists.
pub const SAVE_NAMES: &[&str] = &["new", "replace", "add", "subtract", "intersect"];

/// The parts of an image that a command can use as a gray image.
pub const COMPONENTS: &[&str] = &["luminosity", "red", "green", "blue", "transparency", "mask", "selection"];

/// Finds a channel by its name, or by its number from 0.
pub fn find(s: &StudioSession, p: &Params, key: &str) -> Result<Option<usize>, String> {
    let i = match p.get(key) {
        None => return Ok(None),
        Some(Value::String(name)) if name.is_empty() => return Ok(None),
        Some(Value::String(name)) => s.alpha_channels.iter().position(|c| c.name == *name),
        Some(Value::Number(n)) => n.as_u64().and_then(|i| usize::try_from(i).ok()).filter(|&i| i < s.alpha_channels.len()),
        Some(_) => return Err(format!("`{key}` must be the name of a channel or its number from 0")),
    };
    i.map(Some).ok_or_else(|| format!("`{key}`: there is no such channel"))
}

fn required(s: &StudioSession, p: &Params) -> Result<usize, String> {
    find(s, p, "channel")?.ok_or_else(|| "Missing `channel`: the name of a channel or its number from 0".into())
}

/// Checks a new name. Without a name, the result is the first free name with a number.
fn new_name(s: &StudioSession, name: Option<&str>, base: &str) -> Result<String, String> {
    let used = |n: &str| s.alpha_channels.iter().any(|c| c.name == n);
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) if n.chars().count() > 255 => Err("`name` must have at most 255 characters".into()),
        Some(n) if used(n) => Err(format!("`name`: there is a channel with the name `{n}`")),
        Some(n) => Ok(n.into()),
        None => Ok((1..).map(|i| format!("{base} {i}")).find(|n| !used(n)).unwrap_or_default()),
    }
}

fn add(s: &mut StudioSession, name: String, mask: Mask8, tint: Rgba8) -> Result<usize, String> {
    if s.alpha_channels.len() >= MAX_CHANNELS {
        return Err(format!("A document has at most {MAX_CHANNELS} channels"));
    }
    s.alpha_channels.push(AlphaChannel { name, mask, visible: false, tint });
    s.dirty = true;
    Ok(s.alpha_channels.len() - 1)
}

fn report(s: &StudioSession, i: usize) -> Value {
    let c = &s.alpha_channels[i];
    let mut v = json!({
        "ok": true, "index": i, "name": c.name, "count": s.alpha_channels.len(),
        "selected": mask::stats(&c.mask).selected,
    });
    if let Some(solidity) = s.v5.select.spots.get(&c.name) {
        v["spot"] = json!({"color": [c.tint.r, c.tint.g, c.tint.b], "solidity": solidity});
    }
    v
}

/// Saves the selection to a new channel, or combines it with a channel that exists.
pub fn save(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let op = mask::choice(p, "operation", SAVE_NAMES, 0)?;
    let target = find(s, p, "channel")?;
    let name = p.str("name")?;
    let m = mask::required(s)?;
    match (op, target) {
        (0, None) => {
            let name = new_name(s, name, "Alpha")?;
            let i = add(s, name, m, TINT)?;
            Ok(report(s, i))
        }
        (0, Some(_)) => Err("`operation` is `new`, but `channel` exists. Use replace, add, subtract or intersect.".into()),
        (_, None) => Err("Missing `channel`: the channel that the operation changes".into()),
        (op, Some(i)) => {
            let old = mask::fit(&s.alpha_channels[i].mask, s.doc.w, s.doc.h);
            let op = [Combine::New, Combine::New, Combine::Add, Combine::Subtract, Combine::Intersect][op];
            s.alpha_channels[i].mask = mask::combine(&old, &m, op);
            s.dirty = true;
            Ok(report(s, i))
        }
    }
}

/// The base command: it always makes a channel, and saves all pixels without a selection.
pub fn save_to_alpha(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let name = match p.str("name")? {
        // Callers of the base command can use a name again.
        Some(n) if !n.trim().is_empty() => new_name(s, Some(n), "").or_else(|_| new_name(s, None, n.trim()))?,
        _ => new_name(s, None, "Alpha")?,
    };
    let m = mask::current(s).unwrap_or_else(|| Mask8::new(s.doc.w, s.doc.h, 255));
    let i = add(s, name, m, TINT)?;
    Ok(report(s, i))
}

/// Loads a channel as the selection.
pub fn load(s: &mut StudioSession, p: &Params, key: &str) -> Result<Value, String> {
    let op = Combine::from_params(p)?;
    let invert = p.bool("invert", false)?;
    let i = match find(s, p, key)? {
        Some(i) => i,
        None if s.alpha_channels.is_empty() => return Err("The document has no saved channel".into()),
        None => 0,
    };
    let m = mask::fit(&s.alpha_channels[i].mask, s.doc.w, s.doc.h);
    let name = s.alpha_channels[i].name.clone();
    let mut v = mask::commit_combined(s, "Load Selection", if invert { mask::inverse(&m) } else { m }, op);
    v["name"] = json!(name);
    Ok(v)
}

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    match id {
        "channels.duplicate" => {
            let (name, invert) = (p.str("name")?, p.bool("invert", false)?);
            let i = required(s, p)?;
            let old = &s.alpha_channels[i];
            let m = if invert { mask::inverse(&old.mask) } else { old.mask.clone_mask() };
            let (tint, spot) = (old.tint, s.v5.select.spots.get(&old.name).copied());
            let base = format!("{} copy", old.name);
            let name = new_name(s, name, &base)?;
            let n = add(s, name.clone(), m, tint)?;
            if let Some(v) = spot {
                s.v5.select.spots.insert(name, v);
            }
            Ok(report(s, n))
        }
        "channels.delete" => {
            let i = required(s, p)?;
            let c = s.alpha_channels.remove(i);
            s.v5.select.spots.remove(&c.name);
            s.dirty = true;
            Ok(json!({"ok": true, "name": c.name, "count": s.alpha_channels.len()}))
        }
        "channels.rename" => {
            let name = p.str("name")?;
            let i = required(s, p)?;
            let name = name.filter(|n| !n.trim().is_empty()).ok_or("Missing `name`: the new name of the channel")?;
            if s.alpha_channels[i].name != name.trim() {
                let name = new_name(s, Some(name), "")?;
                if let Some(v) = s.v5.select.spots.remove(&s.alpha_channels[i].name) {
                    s.v5.select.spots.insert(name.clone(), v);
                }
                s.alpha_channels[i].name = name;
                s.dirty = true;
            }
            Ok(report(s, i))
        }
        "channels.invert" => {
            let i = required(s, p)?;
            s.alpha_channels[i].mask = mask::inverse(&s.alpha_channels[i].mask);
            s.dirty = true;
            Ok(report(s, i))
        }
        "channels.newSpot" => {
            let name = p.str("name")?;
            let color = p.color("color", Rgba8::new(255, 0, 0, 255))?;
            let solidity = p.u32("solidity", 0, 0..=100)? as u8;
            // The ink covers the selection. Without a selection, the channel has no ink.
            let m = mask::current(s).unwrap_or_else(|| Mask8::new(s.doc.w, s.doc.h, 0));
            let name = new_name(s, name, "Spot Color")?;
            let i = add(s, name.clone(), m, Rgba8::new(color.r, color.g, color.b, 255))?;
            s.alpha_channels[i].visible = true;
            s.v5.select.spots.insert(name, solidity);
            Ok(report(s, i))
        }
        "channels.spotOptions" => {
            let solidity = p.has("solidity").then(|| p.u32("solidity", 0, 0..=100)).transpose()?;
            let color = p.has("color").then(|| p.color("color", TINT)).transpose()?;
            let i = required(s, p)?;
            let name = s.alpha_channels[i].name.clone();
            let old = s.v5.select.spots.get(&name).copied().unwrap_or(0);
            s.v5.select.spots.insert(name, solidity.map_or(old, |v| v as u8));
            if let Some(c) = color {
                s.alpha_channels[i].tint = Rgba8::new(c.r, c.g, c.b, 255);
            }
            s.dirty = true;
            Ok(report(s, i))
        }
        "channels.split" => split(s, p),
        "channels.merge" => merge(s, p),
        "image.applyImage" => apply_image(s, p),
        "image.calculations" => calculations(s, p),
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// Reads the image that `key` names: `merged`, `active`, or the name or number of a layer.
fn source(s: &StudioSession, p: &Params, key: &str) -> Result<Surface, String> {
    match p.get(key) {
        None => sources::image(s, true),
        Some(Value::String(n)) if n.is_empty() || n.eq_ignore_ascii_case("merged") => sources::image(s, true),
        Some(Value::String(n)) if n.eq_ignore_ascii_case("active") => sources::image(s, false),
        Some(v) if v.is_string() || v.is_u64() => {
            let q = json!({"layer": v});
            let l = sources::layer(s, &Params(&q)).map_err(|e| format!("`{key}`: {e}"))?;
            if !l.has_pixels {
                return Err(format!("`{key}`: the layer has no pixels"));
            }
            Ok(sources::place(&l.pixels, l.offset_x, l.offset_y, s.doc.w, s.doc.h))
        }
        Some(_) => Err(format!("`{key}` must be `merged`, `active`, or the name or number of a layer")),
    }
}

/// Reads one gray image: a part of the source image, the selection or a saved channel.
pub fn component(s: &StudioSession, p: &Params, source_key: &str, key: &str, invert_key: &str) -> Result<Mask8, String> {
    let invert = p.bool(invert_key, false)?;
    let part = match p.get(key) {
        None => Some(0),
        Some(Value::String(n)) if n.is_empty() || n.eq_ignore_ascii_case("gray") => Some(0),
        Some(Value::String(n)) => COMPONENTS.iter().position(|c| c.eq_ignore_ascii_case(n)),
        Some(_) => None,
    };
    let m = match part {
        Some(5) => {
            let v = p.get(source_key).cloned().unwrap_or(Value::Null);
            let q = if v == json!("active") || v == json!("merged") { json!({}) } else { json!({"layer": v}) };
            sources::layer_mask(s, sources::layer(s, &Params(&q))?)?
        }
        Some(6) => mask::required(s)?,
        Some(i) => {
            let img = source(s, p, source_key)?;
            match i {
                0 => sources::luminosity(&img),
                4 => sources::alpha(&img),
                c => sources::channel_of(&img, c - 1),
            }
        }
        None => match find(s, p, key)? {
            Some(i) => mask::fit(&s.alpha_channels[i].mask, s.doc.w, s.doc.h),
            None => return Err(format!("`{key}` must be one of: {}, or the name of a channel", COMPONENTS.join(", "))),
        },
    };
    Ok(if invert { mask::inverse(&m) } else { m })
}

/// The blend parameters that Apply Image and Calculations have.
struct Blend {
    mode: BlendMode,
    /// Add and Subtract use the formula `(a ± b) / scale + offset`.
    scaled: Option<(f32, f32)>,
    opacity: u8,
}

impl Blend {
    fn from_params(p: &Params, default: usize) -> Result<Self, String> {
        let (scale, offset) = (p.f32("scale", 1.0, 1.0..=2.0)?, p.f32("offset", 0.0, -255.0..=255.0)?);
        let mode = blend::from_name(MODES[mask::choice(p, "blendMode", MODES, default)?]).unwrap_or(BlendMode::Normal);
        let scaled = matches!(mode, BlendMode::LinearDodge | BlendMode::Subtract).then_some((scale, offset));
        Ok(Self { mode, scaled, opacity: opacity(p)? })
    }

    /// The result of the blend mode for two opaque colors.
    fn color(&self, dst: Rgba8, src: Rgba8) -> (u8, u8, u8) {
        match self.scaled {
            Some((scale, offset)) => {
                let sign = if self.mode == BlendMode::Subtract { -1.0 } else { 1.0 };
                let f = |d: u8, s: u8| ((d as f32 + sign * s as f32) / scale + offset + 0.5).clamp(0.0, 255.0) as u8;
                (f(dst.r, src.r), f(dst.g, src.g), f(dst.b, src.b))
            }
            None => blend_rgb(self.mode, dst, src),
        }
    }
}

pub fn opacity(p: &Params) -> Result<u8, String> {
    Ok((p.f32("opacity", 100.0, 0.0..=100.0)? * 2.55 + 0.5) as u8)
}

/// A mask for the effect, if the caller gives `maskChannel` or `maskSource`.
fn effect_mask(s: &StudioSession, p: &Params) -> Result<Option<Mask8>, String> {
    p.bool("maskInvert", false)?;
    let named = |key: &str| p.get(key).is_some_and(|v| v.as_str() != Some(""));
    if !named("maskChannel") && !named("maskSource") {
        return Ok(None);
    }
    component(s, p, "maskSource", "maskChannel", "maskInvert").map(Some)
}

fn apply_image(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let b = Blend::from_params(p, 3)?;
    let (preserve, invert) = (p.bool("preserveTransparency", false)?, p.bool("invert", false)?);
    let all = matches!(p.get("channel"), None | Some(Value::String(_))) && matches!(p.str("channel")?, None | Some("" | "rgb" | "RGB"));
    let img = if all {
        let mut img = source(s, p, "source")?;
        if invert {
            img.data.par_chunks_exact_mut(4).with_min_len(4096).for_each(|c| c[..3].iter_mut().for_each(|v| *v = 255 - *v));
        }
        img
    } else {
        let m = component(s, p, "source", "channel", "invert")?;
        let data = m.data.par_iter().with_min_len(4096).flat_map_iter(|&v| [v, v, v, 255]).collect();
        sources::surface(m.w, m.h, data)
    };
    let m = effect_mask(s, p)?;
    let layer = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
    let (ox, oy, keep) = (layer.offset_x as i64, layer.offset_y as i64, preserve || layer.flags.alpha_lock);
    crate::studio5::edit::edit_active(s, "Apply Image", |old| {
        let mut new = old.clone_surface();
        new.data.par_chunks_mut(old.w.max(1) as usize * 4).enumerate().for_each(|(y, row)| {
            let dy = y as i64 + oy;
            if dy < 0 || dy >= img.h as i64 {
                return;
            }
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let dx = x as i64 + ox;
                if dx < 0 || dx >= img.w as i64 {
                    continue;
                }
                let i = dy as usize * img.w as usize + dx as usize;
                let src = Rgba8::new(img.data[i * 4], img.data[i * 4 + 1], img.data[i * 4 + 2], img.data[i * 4 + 3]);
                let opacity = m.as_ref().map_or(b.opacity, |m| mask::mul(b.opacity, m.data[i]));
                let dst = Rgba8::new(px[0], px[1], px[2], px[3]);
                let out = match b.scaled {
                    None => blend_rgba8(b.mode, dst, src, opacity, dx as u32, dy as u32),
                    Some(_) => {
                        let (r, g, bl) = b.color(dst, src);
                        // A transparent pixel of the layer has no color for the formula.
                        let c = Rgba8::new(lerp_u8(src.r, r, dst.a), lerp_u8(src.g, g, dst.a), lerp_u8(src.b, bl, dst.a), src.a);
                        blend_rgba8(BlendMode::Normal, dst, c, opacity, dx as u32, dy as u32)
                    }
                };
                if !keep {
                    px.copy_from_slice(&[out.r, out.g, out.b, out.a]);
                } else if dst.a > 0 {
                    px.copy_from_slice(&[out.r, out.g, out.b, dst.a]);
                }
            }
        });
        Ok(new)
    })?;
    Ok(json!({"ok": true, "blendMode": blend::name(b.mode), "opacity": (b.opacity as f32 / 2.55).round(), "masked": m.is_some()}))
}

/// The results of Calculations.
pub const RESULTS: &[&str] = &["newChannel", "selection", "newLayer"];

fn calculations(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let b = Blend::from_params(p, 3)?;
    let result = mask::choice(p, "result", RESULTS, 0)?;
    let name = p.str("name")?;
    let top = component(s, p, "source1", "channel1", "invert1")?;
    let bottom = component(s, p, "source2", "channel2", "invert2")?;
    let m = effect_mask(s, p)?;
    let gray = |v: u8| Rgba8::new(v, v, v, 255);
    // Two gray values have 65 536 combinations, so a table is sufficient for each blend mode.
    let table: Vec<u8> = (0..=u16::MAX).into_par_iter().map(|k| b.color(gray((k >> 8) as u8), gray(k as u8)).0).collect();
    let dissolve = b.mode == BlendMode::Dissolve;
    let w = bottom.w as usize;
    let mut out = bottom.clone_mask();
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let opacity = m.as_ref().map_or(b.opacity, |m| mask::mul(b.opacity, m.data[i]));
            *v = if dissolve {
                blend_rgba8(b.mode, gray(*v), gray(top.data[i]), opacity, x as u32, y as u32).r
            } else {
                lerp_u8(*v, table[(*v as usize) << 8 | top.data[i] as usize], opacity)
            };
        }
    });
    match result {
        0 => {
            let name = new_name(s, name, "Alpha")?;
            let i = add(s, name, out, TINT)?;
            Ok(report(s, i))
        }
        1 => Ok(mask::commit(s, "Calculations", out)),
        _ => {
            s.push_history("Calculations");
            let id = gray_layer(s, name.filter(|n| !n.is_empty()).unwrap_or("Calculations"), &out);
            Ok(json!({"ok": true, "layerId": id}))
        }
    }
}

/// Adds a layer that shows a mask as a gray image. The caller adds the undo step.
fn gray_layer(s: &mut StudioSession, name: &str, m: &Mask8) -> u32 {
    let data = m.data.iter().flat_map(|&v| [v, v, v, 255]).collect();
    add_layer(s, name, sources::surface(m.w, m.h, data))
}

/// Adds a layer with pixels in document size above the active layer and makes it active. The
/// caller adds the undo step. The result is the id of the layer.
pub fn add_layer(s: &mut StudioSession, name: &str, pixels: Surface) -> u32 {
    let id = s.doc.next_layer_id;
    s.doc.next_layer_id = id.wrapping_add(1);
    let mut l = Layer::new_raster(id, name.as_bytes(), pixels.w, pixels.h, Rgba8::transparent());
    let at = s.active_layer_idx().saturating_add(1).min(s.doc.layers.len());
    l.parent_id = s.doc.layers.get(at.saturating_sub(1)).map_or(l.parent_id, |a| a.parent_id);
    l.pixels = pixels;
    s.doc.layers.insert(at, l);
    s.doc.active_layer = at;
    id
}

pub const SPLIT_TO: &[&str] = &["layers", "channels"];

/// Makes one gray layer or one channel from each of the red, green and blue channels.
fn split(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let to = mask::choice(p, "to", SPLIT_TO, 0)?;
    let img = source(s, p, "source")?;
    let parts: Vec<(&str, Mask8)> = ["Red", "Green", "Blue"].into_iter().zip((0..3).map(|c| sources::channel_of(&img, c))).collect();
    if to == 0 {
        s.push_history("Split Channels");
        let ids: Vec<u32> = parts.iter().map(|(n, m)| gray_layer(s, n, m)).collect();
        return Ok(json!({"ok": true, "layerIds": ids}));
    }
    if s.alpha_channels.len() + 3 > MAX_CHANNELS {
        return Err(format!("A document has at most {MAX_CHANNELS} channels"));
    }
    let mut names = Vec::new();
    for (n, m) in parts {
        let name = new_name(s, Some(n), "").or_else(|_| new_name(s, None, n))?;
        add(s, name.clone(), m, TINT)?;
        names.push(name);
    }
    Ok(json!({"ok": true, "channels": names, "count": s.alpha_channels.len()}))
}

/// Makes a color layer from three gray images: saved channels or layers.
fn merge(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let read = |key: &str, default: &str| -> Result<Mask8, String> {
        let v = p.get(key).cloned().unwrap_or_else(|| json!(default));
        let name = v.as_str().map(str::to_string);
        if let Some(c) = s.alpha_channels.iter().find(|c| Some(&c.name) == name.as_ref()) {
            return Ok(mask::fit(&c.mask, s.doc.w, s.doc.h));
        }
        if !v.is_string() && !v.is_u64() {
            return Err(format!("`{key}` must be the name of a channel, or the name or number of a layer"));
        }
        let q = json!({ key: v });
        source(s, &Params(&q), key).map(|i| sources::luminosity(&i))
    };
    let name = p.str("name")?.filter(|n| !n.is_empty()).unwrap_or("Merged Channels");
    // An error in a value of the caller is more useful than an error in a default value.
    for key in ["red", "green", "blue"].into_iter().filter(|k| p.has(k)) {
        read(key, "")?;
    }
    let (r, g, b) = (read("red", "Red")?, read("green", "Green")?, read("blue", "Blue")?);
    let data = r.data.iter().zip(&g.data).zip(&b.data).flat_map(|((&r, &g), &b)| [r, g, b, 255]).collect();
    let img = sources::surface(r.w, r.h, data);
    s.push_history("Merge Channels");
    let id = add_layer(s, name, img);
    Ok(json!({"ok": true, "layerId": id}))
}

/// Draws the ink of the visible spot channels on the merged image, for the canvas and for a
/// proof. An ink with a solidity of 100 hides the image. An ink with 0 is transparent: it
/// multiplies the colors, as ink on paper does.
pub fn draw_spots(s: &StudioSession, img: &mut Surface) {
    for c in s.alpha_channels.iter().filter(|c| c.visible) {
        let Some(&solidity) = s.v5.select.spots.get(&c.name) else { continue };
        if (c.mask.w, c.mask.h) != (img.w, img.h) {
            continue;
        }
        let solid = (solidity.min(100) as u32 * 255 / 100) as u8;
        let ink = [c.tint.r, c.tint.g, c.tint.b];
        img.data.par_chunks_exact_mut(4).with_min_len(4096).zip(c.mask.data.par_iter().with_min_len(4096)).for_each(|(px, &m)| {
            if m > 0 {
                for (v, k) in px[..3].iter_mut().zip(ink) {
                    *v = lerp_u8(*v, lerp_u8(mask::mul(*v, k), k, solid), m);
                }
                px[3] = px[3].max(m);
            }
        });
    }
}

/// Commands that make a selection from a layer, a mask, a channel, a path or the tones.
pub fn select_from(s: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    // All parameters are read before the layer, so a wrong value always gives its own message.
    let op = Combine::from_params(p)?;
    let invert = p.bool("invert", false)?;
    let (label, m) = match id {
        "select.layerTransparency" => ("Layer Transparency", sources::layer_transparency(s, sources::layer(s, p)?)?),
        "select.layerMask" => ("Layer Mask", sources::layer_mask(s, sources::layer(s, p)?)?),
        "select.fromChannel" => ("Channel", component(s, p, "source", "channel", "invert")?),
        _ => {
            let kind = mask::choice(p, "tones", sources::TONES, 0)?;
            let level = p.u32("level", 1, 1..=16)?;
            let img = sources::image(s, p.bool("sampleAllLayers", true)?)?;
            ("Luminosity Mask", sources::tones(&sources::luminosity(&img), kind, level))
        }
    };
    // The function for channels inverts its own result.
    let m = if invert && id != "select.fromChannel" { mask::inverse(&m) } else { m };
    Ok(mask::commit_combined(s, label, m, op))
}
