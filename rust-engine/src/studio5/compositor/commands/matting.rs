//! Layer via Copy, Layer via Cut and matting. Documents with 16 and 32 bits per channel keep
//! their precision.

use super::*;
use crate::studio5::{deep, edit, vector};

/// Runs a change in one undo step. An error takes the change back.
pub(super) fn step<T>(
    s: &mut StudioSession,
    label: &str,
    f: impl FnOnce(&mut StudioSession) -> Result<T, String>,
) -> Result<T, String> {
    s.push_history(label);
    let r = f(s);
    if r.is_err() {
        s.undo();
    }
    r
}

/// The selection for each pixel of a layer. Without a selection, all pixels have 255.
fn weights(s: &StudioSession, l: &Layer) -> Vec<u8> {
    let (w, n) = (l.pixels.w as usize, l.pixels.data.len() / 4);
    if !s.doc.has_selection || w == 0 {
        return vec![255; n];
    }
    let at = |i: usize| {
        let (x, y) = ((i % w) as i64 + l.offset_x as i64, (i / w) as i64 + l.offset_y as i64);
        let inside = x >= 0 && y >= 0 && x < s.doc.w as i64 && y < s.doc.h as i64;
        if inside { s.doc.selection.get(x as u32, y as u32) } else { 0 }
    };
    (0..n).map(at).collect()
}

/// The float pixels of a layer if they have the same size as the 8-bit pixels.
fn float_pixels(s: &StudioSession, l: &Layer) -> Option<DeepBuffer> {
    deep::resolve(s, l.id).filter(|d| (d.w, d.h) == (l.pixels.w, l.pixels.h) && d.rgba.len() == l.pixels.data.len())
}

/// The selected pixels of a layer, and the other pixels.
struct Cut {
    id: u32,
    picked: Layer,
    rest: Surface,
    float: Option<[DeepBuffer; 2]>,
    count: usize,
}

fn cut_layer(s: &StudioSession, id: u32, cut: bool) -> Result<Cut, String> {
    let l = &s.doc.layers[index(s, id)?];
    if !l.has_pixels {
        return Err("The active layer has no pixels".into());
    }
    if cut && (l.flags.locked_all || l.flags.locked_pixels) {
        return Err("The active layer is locked".into());
    }
    let mut picked = l.clone();
    let mut rest = l.pixels.clone_surface();
    let mut float = float_pixels(s, l).map(|d| [d.clone(), d]);
    let weights = weights(s, l);
    let mut count = 0;
    for ((p, r), m) in picked.pixels.data.chunks_exact_mut(4).zip(rest.data.chunks_exact_mut(4)).zip(&weights) {
        let a = ((r[3] as u32 * *m as u32 + 127) / 255) as u8;
        (p[3], r[3]) = (a, r[3] - a);
        count += (a > 0) as usize;
    }
    if let Some([p, r]) = &mut float {
        count = 0;
        let (p, r) = (Arc::make_mut(&mut p.rgba), Arc::make_mut(&mut r.rgba));
        for ((p, r), m) in p.chunks_exact_mut(4).zip(r.chunks_exact_mut(4)).zip(&weights) {
            let a = r[3] * *m as f32 / 255.0;
            (p[3], r[3]) = (a, r[3] - a);
            count += (a > 0.0) as usize;
        }
    }
    Ok(Cut { id, picked, rest, float, count })
}

/// Copies or moves the selected pixels of layers to new layers.
pub(super) fn via(s: &mut StudioSession, p: &Params, cut: bool) -> Res {
    let ids = roots(s, &targets(s, p)?);
    let mut list = ids.iter().map(|i| cut_layer(s, *i, cut)).collect::<Result<Vec<_>, _>>()?;
    list.retain(|c| c.count > 0);
    if list.is_empty() {
        return Err("The selection contains no pixels of the active layer".into());
    }
    let count: usize = list.iter().map(|c| c.count).sum();
    let new = step(s, if cut { "Layer via Cut" } else { "Layer via Copy" }, |s| {
        let mut new = Vec::new();
        for c in list {
            let mut l = c.picked;
            l.name = format!("Layer {}", s.doc.next_layer_id).into_bytes();
            let id = insert_above(s, l, Some(c.id));
            copy_data(s, c.id, id);
            s.v5.deep.layers.remove(&id);
            if s.doc.has_selection {
                // A part of a text, a shape or a smart object has only pixels.
                forget_kind(s, id);
                let i = index(s, id)?;
                s.doc.layers[i].kind = LayerKind::Raster;
            }
            let (picked, rest) = c.float.map_or((None, None), |[a, b]| (Some(a), Some(b)));
            if let Some(d) = picked {
                deep::store(s, id, d)?;
            }
            if cut {
                let i = index(s, c.id)?;
                s.doc.layers[i].pixels = c.rest;
                match rest {
                    Some(d) => deep::store(s, c.id, d)?,
                    None => {
                        s.v5.deep.layers.remove(&c.id);
                    }
                }
            }
            new.push(id);
        }
        Ok(new)
    })?;
    Ok(json!({"ok": true, "layer": new[new.len() - 1], "layers": new, "pixels": count}))
}

/// `layer.matting.*`: changes the color of partly transparent pixels. The alpha stays.
pub(super) fn matting(s: &mut StudioSession, p: &Params, how: &str) -> Res {
    let ids = targets(s, p)?;
    let width = p.i32("width", 1, 1..=64)?;
    // The gray value of the old background. `None` is Defringe.
    let matte = match how {
        "defringe" => None,
        "removeWhiteMatte" => Some(1.0f32),
        "removeBlackMatte" => Some(0.0),
        _ => return Err(format!("Unknown command: layer.matting.{how}")),
    };
    let top = if crate::studio5::deep::is_linear(s.bit_depth) { f32::MAX } else { 1.0 };
    let mut work = Vec::new();
    for id in &ids {
        let l = &s.doc.layers[index(s, *id)?];
        if !l.has_pixels {
            return Err("The layer has no pixels. Select a pixel layer or rasterize this layer.".into());
        }
        if l.flags.locked_all || l.flags.locked_pixels {
            return Err("The layer is locked".into());
        }
        if l.kind == LayerKind::SmartObject || vector::is_shape_layer(s, *id) {
            return Err("Use Rasterize Layer before you change the pixels of this layer".into());
        }
        let weights = weights(s, l);
        let float = float_pixels(s, l).map(|old| {
            let mut new = match matte {
                Some(m) => remove_matte(&old, m, top),
                None => defringe_float(&old, width),
            };
            for ((n, o), m) in Arc::make_mut(&mut new.rgba).chunks_exact_mut(4).zip(old.rgba.chunks_exact(4)).zip(&weights) {
                let m = *m as f32 / 255.0;
                for (n, o) in n.iter_mut().zip(o).take(3) {
                    *n = o + (*n - o) * m;
                }
            }
            new
        });
        let old = &l.pixels;
        let mut new = match matte {
            Some(m) => {
                let mut n = old.clone_surface();
                for q in n.data.chunks_exact_mut(4).filter(|q| q[3] > 0 && q[3] < 255) {
                    let a = q[3] as f32 / 255.0;
                    for c in &mut q[..3] {
                        *c = ((*c as f32 - m * 255.0 * (1.0 - a)) / a + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
                n
            }
            None => defringe(old, width),
        };
        let color = |q: &[u8]| Rgba8::new(q[0], q[1], q[2], q[3]);
        for ((n, o), m) in new.data.chunks_exact_mut(4).zip(old.data.chunks_exact(4)).zip(&weights) {
            let c = edit::mix(color(o), color(n), *m);
            n.copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
        work.push((*id, new, float));
    }
    step(s, if matte.is_some() { "Remove Matte" } else { "Defringe" }, |s| {
        for (id, new, float) in work {
            match float {
                Some(d) => deep::store(s, id, d)?,
                None => {
                    let i = index(s, id)?;
                    s.doc.layers[i].pixels = new;
                }
            }
        }
        s.dirty = true;
        Ok(())
    })?;
    Ok(json!({"ok": true, "layers": ids, "width": width, "matte": matte.map(|m| m * 255.0)}))
}

fn remove_matte(old: &DeepBuffer, matte: f32, top: f32) -> DeepBuffer {
    let mut new = old.clone();
    for q in Arc::make_mut(&mut new.rgba).chunks_exact_mut(4).filter(|q| q[3] > 0.0 && q[3] < 1.0) {
        let a = q[3];
        for c in &mut q[..3] {
            *c = ((*c - matte * (1.0 - a)) / a).clamp(0.0, top);
        }
    }
    new
}

/// The float form of `defringe`.
fn defringe_float(old: &DeepBuffer, width: i32) -> DeepBuffer {
    let mut new = old.clone();
    let (w, h) = (old.w as i32, old.h as i32);
    let pixel = |x: i32, y: i32| {
        let o = (y as usize * w as usize + x as usize) * 4;
        &old.rgba[o..o + 4]
    };
    for (i, n) in Arc::make_mut(&mut new.rgba).chunks_exact_mut(4).enumerate() {
        if n[3] <= 0.0 || n[3] >= 1.0 {
            continue;
        }
        let (x, y) = ((i % w as usize) as i32, (i / w as usize) as i32);
        let mut best: Option<(i32, &[f32])> = None;
        for dy in -width..=width {
            for dx in -width..=width {
                let (qx, qy, d) = (x + dx, y + dy, dx * dx + dy * dy);
                if qx < 0 || qy < 0 || qx >= w || qy >= h || d > width * width + 1 {
                    continue;
                }
                let q = pixel(qx, qy);
                if q[3] >= 1.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, q));
                }
            }
        }
        if let Some((_, q)) = best {
            n[..3].copy_from_slice(&q[..3]);
        }
    }
    new
}
