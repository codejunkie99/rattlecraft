//! Runs a model on the pixels of a layer.
//!
//! The network gets only the colors. The alpha channel does not go through the network: it
//! keeps its values, or a bicubic enlargement for a larger result. Hidden colors under
//! transparent pixels come from the visible pixels next to them, so they make no edges.

use std::borrow::Cow;

use rayon::prelude::*;

use super::control::Control;
use super::layers::{Ratio, ResizeMode, ResizeSpec, resize};
use super::package::{Model, OutputKind};
use super::tensor::{Shape, Tensor};
use super::tiles::{Rect, TileOptions, Tiling};
use crate::rt_core::color::Rgba8;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};

fn to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn to_byte(v: f32) -> u8 {
    // A value that is not a number becomes 0.
    (v * 255.0).round() as u8
}

/// The result size, or an error if it is larger than the largest document.
pub fn result_size(w: u32, h: u32, scale: usize) -> Result<(u32, u32), String> {
    let size = [w, h].map(|v| v as u64 * scale as u64);
    if size.contains(&0) {
        return Err("The layer has no pixels".into());
    }
    if size.iter().any(|v| *v > MAX_DIM as u64) {
        return Err(format!("The result would have {}x{} pixels. The largest side is {MAX_DIM} pixels", size[0], size[1]));
    }
    Ok((size[0] as u32, size[1] as u32))
}

/// Gives each fully transparent pixel the color of a visible pixel near it.
pub fn fill_hidden(src: &Surface) -> Cow<'_, Surface> {
    let hidden = src.data.chunks_exact(4).filter(|p| p[3] == 0).count();
    if hidden == 0 || hidden * 4 == src.data.len() {
        return Cow::Borrowed(src);
    }
    let mut out = src.clone_surface();
    let (w, n) = (src.w as usize, out.data.len() / 4);
    let mut known: Vec<bool> = src.data.chunks_exact(4).map(|p| p[3] != 0).collect();
    let mut copy = |i: usize, from: [Option<usize>; 2]| {
        if known[i] {
            return;
        }
        if let Some(j) = from.into_iter().flatten().find(|j| known[*j]) {
            out.data.copy_within(j * 4..j * 4 + 3, i * 4);
            known[i] = true;
        }
    };
    // One pass down and to the right, and one pass up and to the left, reach all pixels.
    for i in 0..n {
        copy(i, [(i % w > 0).then(|| i - 1), i.checked_sub(w)]);
    }
    for i in (0..n).rev() {
        copy(i, [(i % w + 1 < w).then_some(i + 1), (i + w < n).then_some(i + w)]);
    }
    Cow::Owned(out)
}

/// Divides the image into tiles. An image for a network with steps gets a padding at the right
/// and at the bottom, up to a multiple of the step.
fn tiles(model: &Model, w: usize, h: usize) -> Result<Tiling, String> {
    let m = model.graph.multiple()?;
    let (pw, ph) = (w.next_multiple_of(m[1].max(1)), h.next_multiple_of(m[0].max(1)));
    let options = TileOptions { approximate_overlap: model.overlap, ..Default::default() };
    model.graph.tiling(ph, pw, &options)
}

/// The work for one image, for the progress of several images.
pub fn cost(model: &Model, w: u32, h: u32) -> Result<u64, String> {
    Ok(tiles(model, w as usize, h as usize)?.cost)
}

/// Runs the network. `put` gets the channel, the row, the first column and the values.
fn execute(model: &Model, src: &Surface, noise: f32, control: &Control, mut put: impl FnMut(usize, usize, usize, &[f32])) -> Result<(), String> {
    let (w, h, k) = (src.w as usize, src.h as usize, model.scale);
    let tiling = tiles(model, w, h)?;
    let [low, high] = model.range;
    let table: Vec<f32> = (0..256)
        .map(|v| v as f32 / 255.0)
        .map(|v| low + (high - low) * if model.linear { to_linear(v) } else { v })
        .collect();
    let channels = model.graph.input_channels;
    let read = |r: Rect| -> Result<Tensor, String> {
        let mut t = Tensor::filled(Shape::new(1, channels, r.h, r.w), noise / 255.0)?;
        for y in 0..r.h {
            // The padding repeats the last row and column.
            let row = &src.data[(r.y + y).min(h - 1) * w * 4..][..w * 4];
            for c in 0..3 {
                for (x, v) in t.row_mut(0, c, y).iter_mut().enumerate() {
                    *v = table[row[(r.x + x).min(w - 1) * 4 + c] as usize];
                }
            }
        }
        Ok(t)
    };
    model.graph.run_tiles(&tiling, control, read, |r, t| {
        let visible = r.w.min((w * k).saturating_sub(r.x));
        for y in 0..r.h.min((h * k).saturating_sub(r.y)) {
            for c in 0..t.shape().c {
                put(c, r.y + y, r.x, &t.row(0, c, y)[..visible]);
            }
        }
        Ok(())
    })
}

/// Enlarges one channel of bytes with the bicubic method.
fn enlarge_bytes(data: &[u8], w: usize, h: usize, k: usize) -> Result<Vec<u8>, String> {
    let first = data.first().copied().unwrap_or(0);
    if data.iter().all(|v| *v == first) {
        return Ok(vec![first; w * h * k * k]);
    }
    if k == 1 {
        return Ok(data.to_vec());
    }
    let t = Tensor::from_rows(Shape::new(1, 1, h, w), data.par_iter().map(|v| *v as f32 / 255.0).collect())?;
    let ratio = Ratio { num: k, den: 1 };
    let t = resize(&t, &ResizeSpec { mode: ResizeMode::Bicubic { a: -0.5 }, scale: [ratio; 2] })?;
    Ok(t.data().par_iter().map(|v| to_byte(*v)).collect())
}

pub fn enlarge_mask(m: &Mask8, k: usize) -> Result<Mask8, String> {
    let (w, h) = result_size(m.w, m.h, k)?;
    let mut out = Mask8::new(w, h, 0);
    out.data = enlarge_bytes(&m.data, m.w as usize, m.h as usize, k)?;
    Ok(out)
}

/// Runs a model that gives an image. `noise` is the noise level in steps of an 8-bit image.
/// The caller starts `control`.
pub fn enhance(model: &Model, src: &Surface, noise: f32, control: &Control) -> Result<Surface, String> {
    if model.output == OutputKind::Mask {
        return Err(format!("The model \"{}\" gives a mask and not an image", model.name));
    }
    let k = model.scale;
    let (w, h) = result_size(src.w, src.h, k)?;
    let alpha: Vec<u8> = src.data.chunks_exact(4).map(|p| p[3]).collect();
    if alpha.iter().all(|a| *a == 0) {
        control.advance(cost(model, src.w, src.h)?);
        return Ok(if k == 1 { src.clone_surface() } else { Surface::new(w, h, Rgba8::transparent()) });
    }
    let filled = fill_hidden(src);
    let mut out = Surface::new(w, h, Rgba8::transparent());
    let (row, [low, high]) = (w as usize * 4, model.range);
    let scale = 1.0 / (high - low);
    let residual = model.output == OutputKind::Residual;
    execute(model, &filled, noise, control, |c, y, x, values| {
        let start = y * row + x * 4 + c;
        for (i, v) in values.iter().enumerate() {
            let at = start + i * 4;
            let mut v = if residual { v * scale } else { (v - low) * scale };
            if residual {
                let base = filled.data[at] as f32 / 255.0;
                v += if model.linear { to_linear(base) } else { base };
            }
            out.data[at] = to_byte(if model.linear { from_linear(v) } else { v });
        }
    })?;
    for (d, a) in out.data.chunks_exact_mut(4).zip(enlarge_bytes(&alpha, src.w as usize, src.h as usize, k)?) {
        d[3] = a;
    }
    if k == 1 {
        // Hidden colors do not change.
        for (d, s) in out.data.chunks_exact_mut(4).zip(src.data.chunks_exact(4)).filter(|(_, s)| s[3] == 0) {
            d.copy_from_slice(s);
        }
    }
    Ok(out)
}

/// Runs a segmentation model. Transparent pixels are not part of the mask.
pub fn segment(model: &Model, src: &Surface, control: &Control) -> Result<Mask8, String> {
    if model.output != OutputKind::Mask {
        return Err(format!("The model \"{}\" gives an image and not a mask", model.name));
    }
    let (w, h) = result_size(src.w, src.h, 1)?;
    let mut out = Mask8::new(w, h, 0);
    execute(model, &fill_hidden(src), 0.0, control, |_, y, x, values| {
        for (d, v) in out.data[y * w as usize + x..].iter_mut().zip(values) {
            *d = to_byte(*v);
        }
    })?;
    for (m, p) in out.data.iter_mut().zip(src.data.chunks_exact(4)) {
        *m = (*m as u32 * p[3] as u32 / 255) as u8;
    }
    Ok(out)
}

/// Measures the noise level in steps of an 8-bit image.
///
/// The filter of Immerkaer removes flat areas, ramps and straight edges. The median of the
/// quiet blocks is then the noise, because texture makes only some of the blocks louder.
pub fn estimate_noise(src: &Surface) -> f32 {
    const BLOCK: usize = 16;
    let (w, h) = (src.w as usize, src.h as usize);
    if w < BLOCK + 2 || h < BLOCK + 2 {
        return 0.0;
    }
    let rows = (h - 2) / BLOCK;
    let mut levels: Vec<f32> = (0..rows)
        .into_par_iter()
        .flat_map_iter(|by| {
            (0..(w - 2) / BLOCK).filter_map(move |bx| {
                let (mut sum, mut n) = (0.0f32, 0u32);
                for y in by * BLOCK + 1..=(by + 1) * BLOCK {
                    for x in bx * BLOCK + 1..=(bx + 1) * BLOCK {
                        let at = |dx: usize, dy: usize| &src.data[((y + dy - 1) * w + x + dx - 1) * 4..][..4];
                        // Clipped values and hidden pixels have no information about the noise.
                        if at(1, 1)[3] == 0 || at(1, 1)[..3].iter().any(|v| *v == 0 || *v == 255) {
                            continue;
                        }
                        for c in 0..3 {
                            let v = |dx, dy| at(dx, dy)[c] as f32;
                            let corners = v(0, 0) + v(2, 0) + v(0, 2) + v(2, 2);
                            let sides = v(1, 0) + v(0, 1) + v(2, 1) + v(1, 2);
                            sum += (corners - 2.0 * sides + 4.0 * v(1, 1)).abs();
                        }
                        n += 3;
                    }
                }
                (n as usize >= BLOCK * BLOCK).then(|| sum / n as f32 * (std::f32::consts::PI / 2.0).sqrt() / 6.0)
            })
        })
        .collect();
    if levels.is_empty() {
        return 0.0;
    }
    levels.sort_by(f32::total_cmp);
    levels[levels.len() / 5]
}
