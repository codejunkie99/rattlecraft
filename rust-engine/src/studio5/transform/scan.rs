//! Crop and Straighten Photos: finds the photos on one scan, turns them upright and separates
//! them.
//!
//! The background color is the most frequent color at the image border. The other pixels form
//! connected areas. The convex hull of each large area gives the rectangle with the smallest
//! area, and a line through the border points of each side gives the exact angle.

use serde_json::{Value, json};

use super::matrix::{Mat3, Pt};
use crate::studio5::params::Params;
use super::resample::{Method, Options};
use super::warp::{Window, transform_surface};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// One photo on a scan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Photo {
    pub center: Pt,
    /// The size of the upright photo in pixels.
    pub w: f64,
    pub h: f64,
    /// The clockwise angle of the photo on the scan, -45 to 45 degrees.
    pub angle: f64,
}

/// How to find the photos.
#[derive(Clone, Copy, Debug)]
pub struct Search {
    /// The largest difference to the background color for each channel.
    pub tolerance: u8,
    /// The smallest photo as a part of the scan area, 0 to 1.
    pub min_part: f64,
}

/// The photos of a scan, from top to bottom and from left to right.
pub fn find_photos(s: &Surface, search: &Search) -> Vec<Photo> {
    let (w, h) = (s.w as usize, s.h as usize);
    // A scan at a high resolution has more detail than the search needs.
    let step = (w.max(h) / 1500).max(1);
    let (gw, gh) = (w / step, h / step);
    if gw < 8 || gh < 8 {
        return Vec::new();
    }
    let cell = |x: usize, y: usize| -> [u8; 4] {
        let mut sum = [0u32; 4];
        for i in 0..step * step {
            let p = ((y * step + i / step) * w + x * step + i % step) * 4;
            for c in 0..4 {
                sum[c] += s.data[p + c] as u32;
            }
        }
        sum.map(|v| (v / (step * step) as u32) as u8)
    };
    let grid: Vec<[u8; 4]> = (0..gw * gh).map(|i| cell(i % gw, i / gw)).collect();
    let back = background(&grid, gw, gh);
    let differs = |p: &[u8; 4]| p.iter().zip(&back).any(|(a, b)| a.abs_diff(*b) > search.tolerance);
    let raw: Vec<bool> = grid.iter().map(differs).collect();
    // Dust and paper fibres are thin. An opening with a 3 x 3 square removes them.
    let get = |m: &[bool], x: i64, y: i64| x >= 0 && y >= 0 && x < gw as i64 && y < gh as i64 && m[y as usize * gw + x as usize];
    let around = |m: &[bool], i: usize, all: bool| {
        let (x, y) = ((i % gw) as i64, (i / gw) as i64);
        let mut list = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))).map(|(dx, dy)| get(m, x + dx, y + dy));
        if all { list.all(|v| v) } else { list.any(|v| v) }
    };
    let thin: Vec<bool> = (0..raw.len()).map(|i| around(&raw, i, true)).collect();
    let clean: Vec<bool> = (0..raw.len()).map(|i| around(&thin, i, false)).collect();
    let mut seen = vec![false; clean.len()];
    let mut photos = Vec::new();
    for first in 0..clean.len() {
        if seen[first] || !clean[first] {
            continue;
        }
        // The first and the last pixel of each row are enough for the convex hull.
        let mut rows: Vec<Option<(usize, usize)>> = vec![None; gh];
        let mut stack = vec![first];
        seen[first] = true;
        let mut count = 0usize;
        while let Some(i) = stack.pop() {
            count += 1;
            let (x, y) = (i % gw, i / gw);
            rows[y] = Some(rows[y].map_or((x, x), |r| (r.0.min(x), r.1.max(x))));
            let mut visit = |ok: bool, n: usize| {
                if ok && clean[n] && !seen[n] {
                    seen[n] = true;
                    stack.push(n);
                }
            };
            visit(x > 0, i.wrapping_sub(1));
            visit(x + 1 < gw, i + 1);
            visit(y > 0, i.wrapping_sub(gw));
            visit(y + 1 < gh, i + gw);
        }
        if (count as f64) < search.min_part * (gw * gh) as f64 {
            continue;
        }
        let mut points = Vec::new();
        for (y, r) in rows.iter().enumerate() {
            if let Some((a, b)) = r {
                let (y0, y1) = (y as f64, y as f64 + 1.0);
                points.extend([(*a as f64, y0), (*a as f64, y1), (*b as f64 + 1.0, y0), (*b as f64 + 1.0, y1)]);
            }
        }
        if let Some(p) = rectangle(&hull(points)) {
            let k = step as f64;
            photos.push(Photo { center: (p.center.0 * k, p.center.1 * k), w: p.w * k, h: p.h * k, angle: p.angle });
        }
    }
    // Sort in rows: photos with a small vertical distance are in the same row.
    photos.sort_by(|a: &Photo, b: &Photo| a.center.1.total_cmp(&b.center.1));
    let mut row = 0;
    let mut keyed: Vec<(usize, Photo)> = Vec::new();
    for p in photos {
        if keyed.last().is_some_and(|l| p.center.1 - l.1.center.1 > l.1.h * 0.5) {
            row += 1;
        }
        keyed.push((row, p));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.center.0.total_cmp(&b.1.center.0)));
    keyed.into_iter().map(|k| k.1).collect()
}

/// The most frequent color at the border, as the mean of its color cell.
fn background(grid: &[[u8; 4]], w: usize, h: usize) -> [u8; 4] {
    let border: Vec<[u8; 4]> =
        (0..w).flat_map(|x| [grid[x], grid[(h - 1) * w + x]]).chain((0..h).flat_map(|y| [grid[y * w], grid[y * w + w - 1]])).collect();
    let mut cells = vec![(0u32, [0u32; 4]); 4096];
    for p in &border {
        let c = &mut cells[(p[0] as usize >> 4) << 8 | (p[1] as usize >> 4) << 4 | p[2] as usize >> 4];
        c.0 += 1;
        (0..4).for_each(|i| c.1[i] += p[i] as u32);
    }
    let best = cells.iter().max_by_key(|c| c.0).copied().unwrap_or((1, [255; 4]));
    best.1.map(|v| (v / best.0.max(1)) as u8)
}

fn hull(mut p: Vec<Pt>) -> Vec<Pt> {
    p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    p.dedup();
    let turn = |a: Pt, b: Pt, c: Pt| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    let mut half = |list: &mut dyn Iterator<Item = Pt>| {
        let mut out: Vec<Pt> = Vec::new();
        for q in list {
            while out.len() >= 2 && turn(out[out.len() - 2], out[out.len() - 1], q) <= 0.0 {
                out.pop();
            }
            out.push(q);
        }
        out.pop();
        out
    };
    let mut lower = half(&mut p.iter().copied());
    lower.extend(half(&mut p.iter().rev().copied()));
    lower
}

/// The rectangle with the smallest area around a convex shape, with an exact angle.
fn rectangle(hull: &[Pt]) -> Option<Photo> {
    if hull.len() < 3 {
        return None;
    }
    let measure = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in hull {
            let (u, v) = (p.0 * c + p.1 * s, p.1 * c - p.0 * s);
            b = (b.0.min(u), b.1.min(v), b.2.max(u), b.3.max(v));
        }
        b
    };
    let area = |b: &(f64, f64, f64, f64)| (b.2 - b.0) * (b.3 - b.1);
    let fold = |deg: f64| deg - (deg / 90.0).round() * 90.0;
    let edges = (0..hull.len()).map(|i| {
        let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
        fold((b.1 - a.1).atan2(b.0 - a.0).to_degrees())
    });
    let best = edges.min_by(|a, b| area(&measure(*a)).total_cmp(&area(&measure(*b))))?;
    // The edge of the hull has the steps of the pixels. The mean direction of all hull edges
    // that are almost parallel to it is more exact, with the length as the weight.
    let (mut sum, mut total) = (0.0, 0.0);
    for i in 0..hull.len() {
        let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
        let d = fold((b.1 - a.1).atan2(b.0 - a.0).to_degrees() - best);
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        if d.abs() < 6.0 {
            sum += d * length;
            total += length;
        }
    }
    let angle = fold(best + if total > 0.0 { sum / total } else { 0.0 });
    let b = measure(angle);
    let (s, c) = angle.to_radians().sin_cos();
    let (u, v) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    let (w, h) = (b.2 - b.0, b.3 - b.1);
    (w >= 4.0 && h >= 4.0).then_some(Photo { center: (u * c - v * s, v * c + u * s), w, h, angle })
}

/// Cuts one photo out of the scan. `inset` removes pixels at each edge.
pub fn extract(s: &Surface, p: &Photo, inset: u32, o: &Options) -> Result<Surface, String> {
    let (w, h) = ((p.w - 2.0 * inset as f64).round().max(1.0), (p.h - 2.0 * inset as f64).round().max(1.0));
    // An upright photo at a whole position needs no resampling.
    let angle = if p.angle.abs() < 0.02 { 0.0 } else { p.angle };
    let (mut x, mut y) = (w / 2.0, h / 2.0);
    if angle == 0.0 {
        x = p.center.0 - (p.center.0 - x).round();
        y = p.center.1 - (p.center.1 - y).round();
    }
    let m = Mat3::translate(-p.center.0, -p.center.1).then(&Mat3::rotate_deg(-angle)).then(&Mat3::translate(x, y));
    let placed = transform_surface(s, &m, &Window::canvas(w as u32, h as u32), o)?;
    let mut out = Surface::blank(w as u32, h as u32);
    super::geometry::paste(&mut out, &placed);
    Ok(out)
}

/// The photos of the flat document as new documents, for one window or tab each.
pub fn split_documents(session: &StudioSession, search: &Search, inset: u32, o: &Options) -> Result<Vec<Document>, String> {
    let flat = session.composite_output();
    find_photos(&flat, search)
        .iter()
        .map(|p| {
            let s = extract(&flat, p, inset, o)?;
            let mut d = Document::new(s.w, s.h, Rgba8::transparent());
            d.ppi = session.doc.ppi;
            d.layers[0].pixels = s;
            Ok(d)
        })
        .collect()
}

pub(super) fn command(session: &mut StudioSession, p: &Params, o: Options) -> Result<Value, String> {
    let search = Search { tolerance: p.u32("tolerance", 24, 1..=200)? as u8, min_part: p.f32("minSize", 2.0, 0.1..=90.0)? as f64 / 100.0 };
    let inset = p.u32("inset", 1, 0..=100)?;
    let o = Options { method: if o.method == Method::Automatic { Method::Bicubic } else { o.method }, ..o };
    let output = p.str_or("output", "layers")?;
    if !matches!(output, "layers" | "files") {
        return Err("`output` must be one of: layers, files".into());
    }
    let flat = session.composite_output();
    let photos = find_photos(&flat, &search);
    if photos.is_empty() {
        return Err("No photo was found. Change `tolerance` or `minSize`".into());
    }
    let images = photos.iter().map(|q| extract(&flat, q, inset, &o)).collect::<Result<Vec<_>, _>>()?;
    let mut list: Vec<Value> = photos
        .iter()
        .zip(&images)
        .map(|(q, s)| json!({"x": q.center.0, "y": q.center.1, "width": s.w, "height": s.h, "angle": q.angle}))
        .collect();
    if output == "files" {
        for (i, s) in images.into_iter().enumerate() {
            let mut d = Document::new(s.w, s.h, Rgba8::transparent());
            d.ppi = session.doc.ppi;
            d.layers[0].pixels = s;
            let path = session.io.default_output(&format!("photo-{}.rcraft", i + 1));
            let saved = session.io.write(&path, &crate::rt_core::format::encode_rcraft(&d))?;
            list[i]["path"] = json!(saved.display().to_string());
        }
        return Ok(json!({"ok": true, "count": list.len(), "photos": list}));
    }
    session.push_history("Crop and Straighten Photos");
    for (i, (q, s)) in photos.iter().zip(images).enumerate() {
        let mut l = Layer::new_raster(0, format!("Photo {}", i + 1).as_bytes(), 1, 1, Rgba8::transparent());
        l.offset_x = (q.center.0 - s.w as f64 / 2.0).round() as i32;
        l.offset_y = (q.center.1 - s.h as f64 / 2.0).round() as i32;
        l.pixels = s;
        let index = session.doc.add_layer(l);
        list[i]["layer"] = json!(session.doc.layers[index].id);
    }
    // The scan stays below the photos, but it is hidden.
    let first = session.doc.layers.len() - photos.len();
    session.doc.layers[..first].iter_mut().for_each(|l| l.flags.visible = false);
    session.dirty = true;
    Ok(json!({"ok": true, "count": list.len(), "photos": list}))
}
