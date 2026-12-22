//! Select and Mask: finds the exact edge of a selection and gives it as a selection, a layer
//! mask, a layer or a file.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::lab::{distance2, lab_image};
use super::matting::{self, BACKGROUND, FOREGROUND, UNKNOWN};
use super::{blur, channels, distance, mask, morph, shapes, sources};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// The results of Select and Mask in JSON.
pub const OUTPUTS: &[&str] = &["selection", "layerMask", "newLayer", "newLayerWithMask", "newDocument"];

/// What a brush stroke does to the band where the function looks for the edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    /// Adds the painted area to the band, for example for hair.
    Refine,
    /// Removes the painted area from the band, so the original edge stays.
    Restore,
}

#[derive(Clone, Debug)]
pub struct Stroke {
    pub brush: Brush,
    pub radius: f32,
    pub points: Vec<(f32, f32)>,
}

/// The options of the dialog.
#[derive(Clone, Debug)]
pub struct Options {
    /// Half of the width of the band around the edge in pixels.
    pub radius: f32,
    /// Makes the band narrow at sharp edges and keeps it wide at soft edges.
    pub smart_radius: bool,
    pub strokes: Vec<Stroke>,
    /// 0 to 100.
    pub smooth: f32,
    /// Standard deviation of the blur in pixels.
    pub feather: f32,
    /// 0 to 100.
    pub contrast: f32,
    /// -100 to 100. Positive values make the selection larger.
    pub shift_edge: f32,
    /// 0 to 1. `None` keeps the colors.
    pub decontaminate: Option<f32>,
}

impl Options {
    pub fn from_params(p: &Params) -> Result<Self, String> {
        let amount = p.f32("decontaminateAmount", 100.0, 0.0..=100.0)? / 100.0;
        let decontaminate = p.bool("decontaminate", false)?.then_some(amount);
        Ok(Self {
            radius: p.f32("radius", 0.0, 0.0..=250.0)?,
            smart_radius: p.bool("smartRadius", false)?,
            strokes: strokes(p)?,
            smooth: p.f32("smooth", 0.0, 0.0..=100.0)?,
            feather: p.f32("feather", 0.0, 0.0..=1000.0)?,
            contrast: p.f32("contrast", 0.0, 0.0..=100.0)?,
            shift_edge: p.f32("shiftEdge", 0.0, -100.0..=100.0)?,
            decontaminate,
        })
    }
}

fn strokes(p: &Params) -> Result<Vec<Stroke>, String> {
    let Some(list) = p.array("strokes")? else { return Ok(Vec::new()) };
    if list.len() > 1000 {
        return Err("`strokes` must have at most 1000 strokes".into());
    }
    list.iter()
        .enumerate()
        .map(|(i, v)| {
            let q = Params(v);
            let read = || -> Result<Stroke, String> {
                let brush = [Brush::Refine, Brush::Restore][mask::choice(&q, "mode", &["refine", "restore"], 0)?];
                Ok(Stroke { brush, radius: q.f32("radius", 20.0, 0.5..=2500.0)?, points: shapes::points(&q, "points", 1)? })
            };
            read().map_err(|e| format!("`strokes`: stroke {i}: {e}"))
        })
        .collect()
}

/// Calls `f` for each pixel under a round brush that moves along a line.
fn under_brush(points: &[(f32, f32)], radius: f32, w: usize, h: usize, mut f: impl FnMut(usize)) {
    for k in 0..points.len() {
        let (a, b) = (points[k.saturating_sub(1)], points[k]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx * dx + dy * dy;
        let range = |a: f32, b: f32, n: usize| ((a.min(b) - radius).max(0.0) as usize, ((a.max(b) + radius).ceil().max(0.0) as usize).min(n));
        let ((x0, x1), (y0, y1)) = (range(a.0, b.0, w), range(a.1, b.1, h));
        for y in y0..y1 {
            for x in x0..x1 {
                let (ex, ey) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                let t = if len > 0.0 { ((ex * dx + ey * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
                if (ex - t * dx).hypot(ey - t * dy) <= radius {
                    f(y * w + x);
                }
            }
        }
    }
}

/// Finds the band of unknown pixels: around the edge, with the changes of the brush.
pub fn band(img: &Surface, m: &Mask8, o: &Options) -> Vec<u8> {
    let (w, h) = (m.w as usize, m.h as usize);
    let inside: Vec<u8> = m.data.iter().map(|&v| (v >= 128) as u8).collect();
    let outside: Vec<u8> = inside.iter().map(|&v| 1 - v).collect();
    let mut map: Vec<u8> = inside.iter().map(|&v| if v > 0 { FOREGROUND } else { BACKGROUND }).collect();
    if o.radius > 0.0 {
        let limit = o.radius.ceil() as u32 + 1;
        let (to_in, to_out) = (distance::nearest(w, h, &inside, limit), distance::nearest(w, h, &outside, limit));
        // The distance to the edge is half a pixel less than the distance to the next center.
        let near = |i: usize, r: f32| {
            let p = if inside[i] > 0 { to_out[i] } else { to_in[i] };
            if p == distance::NONE {
                return false;
            }
            let (x, y) = distance::unpack(p);
            (x as f32 - (i % w) as f32).hypot(y as f32 - (i / w) as f32) - 0.5 <= r
        };
        let wide: Vec<u8> = (0..w * h).into_par_iter().with_min_len(4096).map(|i| near(i, o.radius) as u8).collect();
        let keep = if o.smart_radius { soft_part(img, &inside, &wide, o.radius) } else { wide };
        map.iter_mut().enumerate().for_each(|(i, v)| {
            if keep[i] > 0 || (o.smart_radius && near(i, 1.5)) {
                *v = UNKNOWN;
            }
        });
    }
    for s in &o.strokes {
        under_brush(&s.points, s.radius, w, h, |i| {
            map[i] = match s.brush {
                Brush::Refine => UNKNOWN,
                Brush::Restore if inside[i] > 0 => FOREGROUND,
                Brush::Restore => BACKGROUND,
            }
        });
    }
    map
}

/// The part of the band where the colors do not agree with the side of the pixel, and a small
/// area around it. At a sharp edge this is a thin line, and at hair it is the complete band.
fn soft_part(img: &Surface, inside: &[u8], wide: &[u8], radius: f32) -> Vec<u8> {
    let (w, h) = (img.w as usize, img.h as usize);
    let color = lab_image(img);
    // The mean colors of the known pixels of each side near a pixel.
    let sigma = radius.max(2.0);
    let mean = |side: u8| -> Vec<Vec<f32>> {
        let weight = |i: usize| (wide[i] == 0 && inside[i] == side) as u8 as f32;
        (0..4)
            .map(|k| {
                let plane: Vec<f32> = (0..w * h).map(|i| weight(i) * if k < 3 { color[i][k] } else { 1.0 }).collect();
                blur::gaussian(&plane, w, h, sigma, blur::Border::Zero)
            })
            .collect()
    };
    let (outer, inner) = (mean(0), mean(1));
    let at = |m: &[Vec<f32>], i: usize| (m[3][i] > 1e-4).then(|| [m[0][i] / m[3][i], m[1][i] / m[3][i], m[2][i] / m[3][i]]);
    let wrong: Vec<u8> = (0..w * h)
        .into_par_iter()
        .with_min_len(4096)
        .map(|i| {
            if wide[i] == 0 {
                return 0;
            }
            match (at(&inner, i), at(&outer, i)) {
                (Some(f), Some(b)) => {
                    let (own, other) = if inside[i] > 0 { (f, b) } else { (b, f) };
                    // A pixel is clear if it is much nearer to the color of its own side.
                    (distance2(color[i], own) * 9.0 > distance2(color[i], other)) as u8
                }
                _ => 1,
            }
        })
        .collect();
    let reach = 2.0f32;
    let near = distance::nearest(w, h, &wrong, 4);
    (0..w * h)
        .map(|i| {
            if wide[i] == 0 || near[i] == distance::NONE {
                return 0;
            }
            let (x, y) = distance::unpack(near[i]);
            ((x as f32 - (i % w) as f32).hypot(y as f32 - (i / w) as f32) <= reach) as u8
        })
        .collect()
}

/// Calculates the refined mask.
pub fn refine(img: &Surface, m: &Mask8, o: &Options) -> Mask8 {
    let mut out = if o.radius > 0.0 || !o.strokes.is_empty() {
        let map = band(img, m, o);
        let alpha = matting::solve(img, &map);
        // A known pixel keeps its value, so a soft edge outside of the band does not change.
        let data = (0..map.len()).map(|i| if map[i] == UNKNOWN { (alpha[i] * 255.0 + 0.5) as u8 } else { m.data[i] }).collect();
        Mask8 { w: m.w, h: m.h, data }
    } else {
        m.clone_mask()
    };
    if o.smooth > 0.0 {
        // A blur removes small corners. The steeper slope then makes the edge sharp again.
        let sigma = o.smooth / 10.0;
        let slope = (sigma * 2.5).max(1.0);
        out = mask::map(&blur::gaussian_mask(&out, sigma, blur::Border::Repeat), |v| level((v as f32 - 127.5) * slope + 127.5));
    }
    if o.feather > 0.0 {
        out = morph::feather(&out, o.feather, false);
    }
    if o.contrast > 0.0 {
        let slope = 1.0 / (1.0 - o.contrast / 100.0).max(1e-3);
        out = mask::map(&out, |v| level((v as f32 - 127.5) * slope + 127.5));
    }
    if o.shift_edge != 0.0 {
        // 100 % moves the edge by the width of its soft area, and by at least 10 pixels.
        let distance = (o.shift_edge.abs() / 100.0 * o.radius.max(o.feather).max(10.0)).min(morph::MAX_RADIUS);
        out = if o.shift_edge > 0.0 { morph::expand(&out, distance) } else { morph::contract(&out, distance, false) };
    }
    out
}

fn level(v: f32) -> u8 {
    (v + 0.5).clamp(0.0, 255.0) as u8
}

/// Replaces the colors at the edge with the colors of the foreground. The alpha stays.
pub fn decontaminate(img: &Surface, m: &Mask8, amount: f32) -> Surface {
    let mut out = img.clone_surface();
    let st = mask::stats(m);
    let Some((x, y, w, h)) = st.bounds else { return out };
    // Only the area of the selection is necessary, with some background around it.
    let (x0, y0) = (x.saturating_sub(8), y.saturating_sub(8));
    let (x1, y1) = ((x + w + 8).min(img.w), (y + h + 8).min(img.h));
    let part = sources::place(img, -(x0 as i32), -(y0 as i32), x1 - x0, y1 - y0);
    let cut = mask::shift(m, -(x0 as i64), -(y0 as i64), x1 - x0, y1 - y0);
    let alpha: Vec<f32> = cut.data.iter().map(|&v| v as f32 / 255.0).collect();
    let color = matting::foreground(&part, &alpha);
    let pw = part.w as usize;
    out.data.par_chunks_mut(img.w as usize * 4).enumerate().for_each(|(row, px)| {
        if row < y0 as usize || row >= y1 as usize {
            return;
        }
        for (i, c) in px[x0 as usize * 4..x1 as usize * 4].chunks_exact_mut(4).enumerate() {
            let n = (row - y0 as usize) * pw + i;
            if cut.data[n] < 255 {
                for (v, f) in c.iter_mut().zip(color[n]) {
                    *v = level(*v as f32 + (f * 255.0 - *v as f32) * amount);
                }
            }
        }
    });
    out
}

/// Runs the command. Without a selection, the visible pixels of the active layer are the
/// start.
pub fn select_and_mask(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let o = Options::from_params(p)?;
    let output = mask::choice(p, "output", OUTPUTS, 0)?;
    let all = p.bool("sampleAllLayers", true)?;
    let name = p.str("name")?.filter(|n| !n.is_empty());
    let path = p.str("path")?.filter(|n| !n.is_empty());
    let start = match mask::current(s) {
        Some(m) => m,
        None => {
            let l = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
            let m = sources::layer_transparency(s, l)?;
            if mask::stats(&m).bounds.is_none() {
                return Err("There is no selection, and the active layer is empty".into());
            }
            m
        }
    };
    let img = sources::image(s, all)?;
    let m = refine(&img, &start, &o);
    let st = mask::stats(&m);
    if output == 0 {
        let mut v = mask::commit(s, "Select and Mask", m);
        v["output"] = json!(OUTPUTS[0]);
        return Ok(v);
    }
    let mut v = mask::report(&st);
    v["output"] = json!(OUTPUTS[output]);
    if st.bounds.is_none() {
        return Err("The result has no pixels, so there is nothing to put out".into());
    }
    let active = s.active_layer_idx();
    if output == 1 {
        let l = s.doc.layers.get(active).ok_or("The document has no layer")?;
        if l.flags.locked_all {
            return Err("The active layer is locked".into());
        }
        s.push_history("Select and Mask");
        clear_selection(s, start);
        v["hasSelection"] = json!(false);
        let l = &mut s.doc.layers[active];
        l.has_mask = true;
        l.flags.mask_enabled = true;
        l.mask = m;
        v["layerId"] = json!(l.id);
        return Ok(v);
    }
    // The result shows the pixels of the active layer. If it has none, it shows the merged image.
    let own = if all { sources::image(s, false).unwrap_or(img) } else { img };
    let mut colors = match o.decontaminate {
        Some(amount) => decontaminate(&own, &m, amount),
        None => own,
    };
    let base = s.doc.layers.get(active).map(|l| String::from_utf8_lossy(&l.name).into_owned()).unwrap_or_default();
    let name = name.map_or_else(|| format!("{base} copy"), str::to_string);
    if output != 3 {
        colors
            .data
            .par_chunks_exact_mut(4)
            .with_min_len(4096)
            .zip(m.data.par_iter().with_min_len(4096))
            .for_each(|(c, &a)| c[3] = mask::mul(c[3], a));
    }
    if output == 4 {
        let path = path.map(std::path::PathBuf::from).unwrap_or_else(|| s.io.default_output("cutout.png"));
        let bytes = crate::rt_core::format::encode_png_rgba(&colors);
        let written = s.io.write(&path, &bytes)?;
        v["path"] = json!(written.display().to_string());
        return Ok(v);
    }
    s.push_history("Select and Mask");
    clear_selection(s, start);
    v["hasSelection"] = json!(false);
    let id = channels::add_layer(s, &name, colors);
    // The new layer replaces the old one in the image.
    if let Some(l) = s.doc.layers.get_mut(active) {
        l.flags.visible = false;
    }
    if output == 3 {
        if let Some(i) = s.doc.find_layer_index(id) {
            let l = &mut s.doc.layers[i];
            l.has_mask = true;
            l.flags.mask_enabled = true;
            l.mask = m;
        }
    }
    v["layerId"] = json!(id);
    Ok(v)
}

/// The mask or the new layer takes the place of the selection. "Reselect" gives it back.
fn clear_selection(s: &mut StudioSession, old: Mask8) {
    s.v5.select.last = Some(std::sync::Arc::new(old));
    s.doc.has_selection = false;
    s.doc.selection = Mask8::new(1, 1, 0);
}
