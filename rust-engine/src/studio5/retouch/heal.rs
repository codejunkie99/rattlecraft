//! Healing tools: Healing Brush, Spot Healing Brush, Patch and Red Eye.
//!
//! A healing tool copies source pixels and adds a correction. The correction is a smooth
//! surface that has the difference between the destination and the source at the border of the
//! area. So the texture comes from the source, and color and light come from the destination.

use serde_json::{Value, json};

use crate::rt_core::color::BlendMode;
use crate::session::StudioSession;
use crate::studio5::params::{ParamSpec, Unit};

use super::brush::{Dab, RoundBrush, Sample, brush_specs, parse_point, parse_point_list, parse_points};
use super::canvas::{Bounds, CLEAR, Image, Plane, Px, SAMPLE_NAMES, SampleFrom, Sampler, Target, Tiles};
use super::clone::{CloneSource, PATTERN, Paint, SAMPLE, open_source, read_pattern, sampled, source_pixels};
use super::mix::{lerp, over};
use super::noise::Rng;
use super::patchmatch::{Fill, Guide, around, context, fill};
use super::region::{Component, MAX_REGION, components, crop, masked_blur, point_bounds, polygon, selection_on};
use super::solver::{System, V4};
use super::stroke::{DabTool, DragTool, Opened, dabs_area, report, with_target};
use super::{read, specs};

/// Below this alpha a pixel has no reliable color.
const SEEN: f32 = 0.02;

#[derive(Clone, Copy, Debug)]
pub struct HealOptions {
    /// 1 to 7: how far the color of the border goes into the area. 7 has no limit.
    pub diffusion: i32,
    /// Reduces the influence of border pixels that belong to another object.
    pub protect_edges: bool,
}

impl Default for HealOptions {
    fn default() -> Self {
        Self { diffusion: 5, protect_edges: true }
    }
}

fn difference(a: Px, b: Px) -> V4 {
    std::array::from_fn(|c| a[c] - b[c])
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let k = v.len() / 2;
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

/// The weight of each border value. A value that differs much from the values around it
/// probably belongs to another object, and gets a small weight.
fn border_weights(at: &[(f32, f32)], d: &[V4], reach: f32) -> Vec<f32> {
    let step = (at.len() / 400).max(1);
    at.iter()
        .zip(d)
        .map(|(p, own)| {
            let near: Vec<&V4> =
                at.iter().zip(d).step_by(step).filter(|(q, _)| (q.0 - p.0).abs() <= reach && (q.1 - p.1).abs() <= reach).map(|(_, v)| v).collect();
            let mut far = 0.0f32;
            let mut spread = 0.0f32;
            for c in 0..3 {
                let mut v: Vec<f32> = near.iter().map(|v| v[c]).collect();
                let m = median(&mut v);
                v.iter_mut().for_each(|v| *v = (*v - m).abs());
                spread = spread.max(median(&mut v));
                far = far.max((own[c] - m).abs());
            }
            let limit = (24.0f32 / 255.0).max(3.0 * 1.4826 * spread);
            if far <= limit { 1.0 } else { (limit / far).powi(4).max(1e-4) }
        })
        .collect()
}

/// Adapts the source pixels to the surroundings of the area.
///
/// All grids cover `area`. The result has a value for each pixel in `inside`. A pixel without
/// a source color gets a transparent result. `mixed` takes, for each pair of neighbors, the
/// stronger detail of the source and the destination.
pub fn seamless(area: Bounds, inside: &[bool], dest: &[Px], source: &[Px], o: HealOptions, mixed: bool) -> Vec<Px> {
    let w = area.w();
    let mut out = vec![CLEAR; inside.len()];
    let usable: Vec<bool> = (0..inside.len()).map(|i| inside[i] && source[i][3] > SEEN).collect();
    for part in components(&usable, w) {
        heal_part(&part, area, &usable, inside, dest, source, o, mixed, &mut out);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn heal_part(
    part: &Component,
    area: Bounds,
    usable: &[bool],
    inside: &[bool],
    dest: &[Px],
    source: &[Px],
    o: HealOptions,
    mixed: bool,
    out: &mut [Px],
) {
    let w = area.w();
    let b = part.bounds;
    let bw = b.w();
    let local = |i: usize| (i / w - b.y0 as usize) * bw + i % w - b.x0 as usize;
    let global = |k: usize| (k / bw + b.y0 as usize) * w + k % bw + b.x0 as usize;
    let mut mine = vec![false; b.area()];
    for &i in &part.cells {
        mine[local(i)] = true;
    }
    // The border: pairs of an inside pixel and a known neighbor outside.
    let mut pairs = Vec::new();
    let mut perimeter = 0usize;
    for &i in &part.cells {
        for j in around(i, w, usable.len()) {
            if !usable[j] {
                perimeter += 1;
                if !inside[j] && dest[j][3] > SEEN && source[j][3] > SEEN {
                    pairs.push((i, j));
                }
            }
        }
    }
    let size = 2.0 * part.cells.len() as f32 / perimeter.max(1) as f32;
    let at: Vec<(f32, f32)> = pairs.iter().map(|p| ((p.1 % w) as f32, (p.1 / w) as f32)).collect();
    let d: Vec<V4> = pairs.iter().map(|p| difference(dest[p.1], source[p.1])).collect();
    let weights = if o.protect_edges { border_weights(&at, &d, 2.5 * size + 4.0) } else { vec![1.0; d.len()] };
    let mut sys = System::new(bw, b.h(), mine);
    sys.connect(|a, c| {
        if !mixed {
            return (1.0, [0.0; 4]);
        }
        let (i, j) = (global(a), global(c));
        let (s, t) = (difference(source[i], source[j]), difference(dest[i], dest[j]));
        let strength = |v: V4| v[0].abs() + v[1].abs() + v[2].abs();
        // The unknown is result - source, so the wanted difference is t - s or zero.
        (1.0, if strength(t) > strength(s) { difference(t, s) } else { [0.0; 4] })
    });
    for ((p, d), weight) in pairs.iter().zip(&d).zip(weights) {
        sys.connect_known(local(p.0), weight, *d);
    }
    // The tie pulls the correction to zero, so the color of the source stays in the center.
    let tie = if o.diffusion >= 7 { 0.0 } else { (size * 2f32.powi(o.diffusion - 3)).max(0.5).powi(-2) };
    for &i in &part.cells {
        sys.tie(local(i), tie + 1e-9, [0.0; 4]);
    }
    let mut x = vec![[0.0; 4]; b.area()];
    sys.solve(&mut x, 5e-5, 80);
    for &i in &part.cells {
        let (s, h) = (source[i], x[local(i)]);
        out[i] = std::array::from_fn(|c| if c == 3 { (s[3] + h[3]).clamp(0.0, 1.0) } else { (s[c] + h[c]).max(0.0) });
    }
}

/// Paints healed pixels into the layer. `cover` and `healed` cover `area`.
pub fn paint_result(
    target: &mut Target,
    session: &mut StudioSession,
    area: Bounds,
    cover: &[f32],
    healed: &[Px],
    mode: BlendMode,
    opacity: f32,
) -> Result<(), String> {
    let (before, lock, w) = (target.before.clone(), target.alpha_lock, area.w());
    let mut weight = vec![1.0; area.area()];
    for (j, row) in weight.chunks_mut(w.max(1)).enumerate() {
        target.selection_row(area.y0 + j as i32, area.x0, row);
    }
    target.render(session, area, &|y, x0, out| {
        before.read_row(y, x0, out);
        let at = (y - area.y0) as usize * w + (x0 - area.x0) as usize;
        for (i, o) in out.iter_mut().enumerate() {
            let k = at + i;
            let t = cover[k] * weight[k] * opacity;
            if t > 0.0 && healed[k][3] > 0.0 {
                *o = over(mode, *o, healed[k], t, lock, x0 + i as i32, y);
            }
        }
    })
}

pub fn check_size(area: Bounds) -> Result<(), String> {
    if area.area() > MAX_REGION {
        return Err(format!("The healed area is too large: {} x {} pixels. The maximum is {MAX_REGION} pixels.", area.w(), area.h()));
    }
    Ok(())
}

/// The smallest cover that a healing tool uses.
const LEAST: f32 = 0.5 / 255.0;

// ---- Healing Brush ----

const HEAL_MODES: &[&str] = &["normal", "replace", "multiply", "screen", "darken", "lighten", "color", "luminosity"];

fn heal_mode(i: usize) -> BlendMode {
    use BlendMode::*;
    [Normal, Normal, Multiply, Screen, Darken, Lighten, Color, Luminosity][i.min(7)]
}

pub const DIFFUSION: [ParamSpec; 2] =
    [ParamSpec::int("diffusion", "Diffusion", Unit::None, 1, 7, 5), ParamSpec::bool("protectEdges", "Protect Strong Edges", true)];

pub const HEALING_SPECS: &[ParamSpec] = specs![
    brush_specs(40.0, 80.0, 25.0),
    [
        ParamSpec::choice("mode", "Mode", HEAL_MODES, 0),
        ParamSpec::choice("sourceType", "Source", &["sampled", "pattern"], 0),
        ParamSpec::bool("aligned", "Aligned", true),
        ParamSpec::int("slot", "Clone Source (0 = active)", Unit::None, 0, 5, 0),
    ],
    DIFFUSION,
    PATTERN,
    SAMPLE
];

struct Healing {
    /// The clone source. `None` for a pattern.
    source: Option<(usize, CloneSource, Image)>,
    paint: Paint,
    aligned: bool,
    dest: Image,
    cover: Tiles,
    area: Bounds,
    mode: BlendMode,
    replace: bool,
    options: HealOptions,
}

/// Adds dabs to a cover buffer.
fn add_cover(cover: &mut Tiles, dabs: &[Dab]) {
    for d in dabs {
        let mut c = cover.load(d.area);
        for (o, v) in c.iter_mut().zip(&d.cover) {
            *o += (1.0 - *o) * v;
        }
        cover.store(d.area, &c, |_, _| {});
    }
}

impl DabTool for Healing {
    fn start(&mut self, _target: &mut Target, first: Sample) -> Result<(), String> {
        if let Some((_, s, image)) = &mut self.source {
            let first = (first.x, first.y);
            let anchor = if self.aligned { s.anchor.unwrap_or(first) } else { first };
            s.anchor = Some(anchor);
            self.paint = Paint::Image(Sampler::affine(image.clone(), s.matrix(s.point.unwrap_or(first), anchor)));
        }
        Ok(())
    }

    /// While the pointer moves, the layer shows the source pixels without the correction.
    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        add_cover(&mut self.cover, dabs);
        let area = dabs_area(dabs);
        self.area = self.area.union(area);
        let mut source = vec![CLEAR; area.area()];
        for (j, row) in source.chunks_mut(area.w().max(1)).enumerate() {
            self.paint.read_row(area.y0 + j as i32, area.x0, row);
        }
        paint_result(target, session, area, &self.cover.load(area), &source, self.mode, 1.0)?;
        Ok(area)
    }

    fn finish(&mut self, target: &mut Target, session: &mut StudioSession) -> Result<Value, String> {
        let area = self.area.grow(1).intersect(target.canvas);
        check_size(area)?;
        let cover = self.cover.load(area);
        if !self.replace && !area.is_empty() {
            let mut source = vec![CLEAR; area.area()];
            super::stroke::rows_mut(&mut source, area.w(), area.area(), |j, row| self.paint.read_row(area.y0 + j as i32, area.x0, row));
            let inside: Vec<bool> = cover.iter().map(|c| *c > LEAST).collect();
            let healed = seamless(area, &inside, &self.dest.read(area), &source, self.options, false);
            paint_result(target, session, area, &cover, &healed, self.mode, 1.0)?;
        }
        Ok(match &self.source {
            Some((slot, s, _)) => {
                session.v5.retouch.sources[*slot] = s.clone();
                json!({"cloneSource": s.json(*slot)})
            }
            None => Value::Null,
        })
    }
}

pub fn options(v: &crate::studio5::filters::registry::Values) -> HealOptions {
    HealOptions { diffusion: v.int("diffusion"), protect_edges: v.bool("protectEdges") }
}

pub fn open_healing(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(HEALING_SPECS, params)?;
    let pattern = v.choice("sourceType") == 1;
    let source = if pattern { None } else { Some(open_source(session, params)?) };
    let tile = if pattern { Some(read_pattern(session, params, v.int("pattern"), v.float("patternScale"))?.1) } else { None };
    let (from, skip) = (SampleFrom::from_index(v.choice("sample")), v.bool("ignoreAdjustments"));
    let (target, (dest, source)) = with_target(session, Plane::Pixels, |session, target| {
        let dest = sampled(session, target, from, skip);
        let source = match source {
            Some((slot, s)) => {
                let image = source_pixels(session, target, &s.image, from, skip)?;
                Some((slot, s, image))
            }
            None => None,
        };
        Ok((dest, source))
    })?;
    let paint = match tile {
        Some(t) => Paint::Tile(t),
        None => Paint::Image(Sampler::shifted(dest.clone(), 0, 0)),
    };
    let tool = Healing {
        source,
        paint,
        aligned: v.bool("aligned"),
        dest,
        cover: Tiles::new(1),
        area: Bounds::EMPTY,
        mode: heal_mode(v.choice("mode")),
        replace: v.choice("mode") == 1,
        options: options(&v),
    };
    Ok(Opened::brush("Healing Brush", target, RoundBrush::from_values(&v), tool))
}

// ---- Spot Healing Brush ----

pub const SPOT_SPECS: &[ParamSpec] = specs![
    brush_specs(30.0, 80.0, 25.0),
    [
        ParamSpec::choice("mode", "Mode", HEAL_MODES, 0),
        ParamSpec::choice("type", "Type", &["contentAware", "createTexture", "proximityMatch"], 0),
        ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),
    ],
    DIFFUSION,
    [ParamSpec::choice("sample", "Sample", SAMPLE_NAMES, 0)]
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotKind {
    ContentAware,
    CreateTexture,
    ProximityMatch,
}

struct Spot {
    dest: Image,
    cover: Tiles,
    area: Bounds,
    kind: SpotKind,
    mode: BlendMode,
    replace: bool,
    options: HealOptions,
    seed: u32,
}

impl DabTool for Spot {
    /// While the pointer moves, the layer shows the marked area darker.
    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        add_cover(&mut self.cover, dabs);
        let area = dabs_area(dabs);
        self.area = self.area.union(area);
        let (before, cover) = (target.before.clone(), &self.cover);
        target.render(session, area, &|y, x0, out| {
            before.read_row(y, x0, out);
            let mut c = vec![0.0; out.len()];
            cover.read_row(y, x0, &mut c);
            for (o, c) in out.iter_mut().zip(c) {
                let k = 1.0 - 0.45 * c;
                *o = [o[0] * k, o[1] * k, o[2] * k, o[3]];
            }
        })?;
        Ok(area)
    }

    fn finish(&mut self, target: &mut Target, session: &mut StudioSession) -> Result<Value, String> {
        let area = self.area.grow(1).intersect(target.canvas);
        check_size(area)?;
        if area.is_empty() {
            return Ok(Value::Null);
        }
        let cover = self.cover.load(area);
        let inside: Vec<bool> = cover.iter().map(|c| *c > LEAST).collect();
        let o = if self.replace { None } else { Some(self.options) };
        let healed = heal_spots(&self.dest, target.canvas, area, &inside, self.kind, o, self.seed)?;
        paint_result(target, session, area, &cover, &healed, self.mode, 1.0)?;
        Ok(json!({"spots": components(&inside, area.w()).len()}))
    }
}

/// Replaces the pixels in `inside` with pixels that fit to their surroundings. `options` =
/// `None` copies the pixels without the color correction.
pub fn heal_spots(
    dest: &Image,
    canvas: Bounds,
    area: Bounds,
    inside: &[bool],
    kind: SpotKind,
    options: Option<HealOptions>,
    seed: u32,
) -> Result<Vec<Px>, String> {
    let mut out = vec![CLEAR; inside.len()];
    for (n, part) in components(inside, area.w()).into_iter().enumerate() {
        let colors = heal_group(dest, canvas, area, inside, &part, kind, options, seed.wrapping_add(n as u32 * 7919))?;
        part.cells.iter().zip(colors).for_each(|(i, c)| out[*i] = c);
    }
    Ok(out)
}

/// Heals one group of cells. The other cells in `inside` are not a source. The result has one
/// color for each cell of the group.
#[allow(clippy::too_many_arguments)]
pub fn heal_group(
    dest: &Image,
    canvas: Bounds,
    area: Bounds,
    inside: &[bool],
    part: &Component,
    kind: SpotKind,
    options: Option<HealOptions>,
    seed: u32,
) -> Result<Vec<Px>, String> {
    let win = context(part.bounds.shift(area.x0, area.y0), canvas, 0);
    check_size(win)?;
    let px = dest.read(win);
    let blocked = crop(inside, area, win, false);
    let at = |i: usize| {
        let (x, y) = ((i % area.w()) as i32 + area.x0 - win.x0, (i / area.w()) as i32 + area.y0 - win.y0);
        y as usize * win.w() + x as usize
    };
    let mut mine = vec![false; win.area()];
    part.cells.iter().for_each(|i| mine[at(*i)] = true);
    let known: Vec<bool> = px.iter().zip(&blocked).map(|(p, b)| !b && p[3] > SEEN).collect();
    if !known.iter().any(|k| *k) {
        return Err("There are no pixels around the area to heal it".into());
    }
    let result = match kind {
        SpotKind::CreateTexture => texture(win, &px, &mine, &known, seed),
        SpotKind::ProximityMatch => match proximity(win, &px, &mine, &blocked) {
            Some((dx, dy)) => {
                let src: Vec<Px> = dest.read(win.shift(dx, dy));
                match options {
                    Some(o) => seamless(win, &mine, &px, &src, o, false),
                    None => src,
                }
            }
            // Without room for a copy, the smooth surface with grain is the best result.
            None => texture(win, &px, &mine, &known, seed),
        },
        SpotKind::ContentAware => match fill(&Fill { w: win.w(), px: &px, hole: &blocked, known: &known, source: &known, guide: None, seed }) {
            Ok(f) => {
                if options.is_some() {
                    f.joined
                } else {
                    f.copied
                }
            }
            Err(_) => texture(win, &px, &mine, &known, seed),
        },
    };
    Ok(part.cells.iter().map(|i| result[at(*i)]).collect())
}

/// Reads `offset` [dx, dy] in full pixels.
pub fn read_offset(params: &Value) -> Result<Option<(i32, i32)>, String> {
    let Some(v) = params.get("offset").filter(|v| !v.is_null()) else { return Ok(None) };
    let p = parse_point(v).map_err(|e| format!("`offset`: {e}"))?;
    Ok(Some((p.x.round() as i32, p.y.round() as i32)))
}

/// Finds the offset to the area that has the most similar border.
fn proximity(win: Bounds, px: &[Px], mine: &[bool], blocked: &[bool]) -> Option<(i32, i32)> {
    let (w, h) = (win.w() as i32, win.h() as i32);
    let cells: Vec<usize> = (0..mine.len()).filter(|i| mine[*i]).collect();
    let near = |i: usize, r: i32| {
        let (x, y) = (i as i32 % w, i as i32 / w);
        (-r..=r)
            .flat_map(move |dy| (-r..=r).map(move |dx| (x + dx, y + dy)))
            .filter(move |(u, v)| *u >= 0 && *v >= 0 && *u < w && *v < h)
            .map(move |(u, v)| (v * w + u) as usize)
    };
    let mut ring: Vec<usize> = cells.iter().flat_map(|i| near(*i, 2)).filter(|j| !blocked[*j] && px[*j][3] > SEEN).collect();
    ring.sort_unstable();
    ring.dedup();
    let (first, last) = (*cells.first()?, *cells.last()?);
    if ring.is_empty() {
        return None;
    }
    let (x0, x1) = cells.iter().map(|i| *i as i32 % w).fold((i32::MAX, 0), |(a, b), x| (a.min(x), b.max(x)));
    let size = (x1 - x0 + 1).max((last as i32 / w) - (first as i32 / w) + 1) + 3;
    let thin = |v: &[usize], n: usize| -> Vec<usize> { v.iter().step_by((v.len() / n).max(1)).copied().collect() };
    let (ring_part, cell_part) = (thin(&ring, 400), thin(&cells, 400));
    let moved = |i: usize, dx: i32, dy: i32| -> Option<usize> {
        let (x, y) = (i as i32 % w + dx, i as i32 / w + dy);
        let k = (y * w + x) as usize;
        (x >= 0 && y >= 0 && x < w && y < h && !blocked[k] && px[k][3] > SEEN).then_some(k)
    };
    let edge = |i: usize| -> f32 {
        let next = if (i as i32 % w) + 1 < w { i + 1 } else { i };
        let below = if i + (w as usize) < px.len() { i + w as usize } else { i };
        (0..3).map(|c| (px[next][c] - px[i][c]).powi(2) + (px[below][c] - px[i][c]).powi(2)).sum()
    };
    let ring_edge = ring_part.iter().map(|i| edge(*i)).sum::<f32>() / ring_part.len() as f32;
    let cost = |dx: i32, dy: i32| -> f32 {
        let (mut mean, mut square, mut n) = ([0.0f32; 3], 0.0f32, 0.0f32);
        for &i in &ring_part {
            // The border of the source may leave the picture, but it must not touch a spot.
            let Some(k) = moved(i, dx, dy) else { return f32::MAX };
            n += 1.0;
            for c in 0..3 {
                let d = px[k][c] - px[i][c];
                mean[c] += d;
                square += d * d;
            }
        }
        let mean2: f32 = mean.iter().map(|m| (m / n).powi(2)).sum();
        let mut detail = 0.0;
        for &i in &cell_part {
            let Some(k) = moved(i, dx, dy) else { return f32::MAX };
            detail += edge(k);
        }
        detail /= cell_part.len() as f32;
        // The correction removes a constant difference, so it costs less than a difference in
        // texture. More detail than at the border is probably another spot or an edge.
        let far = ((dx * dx + dy * dy) as f32).sqrt() / size as f32;
        (square / n - mean2) + 0.1 * mean2 + (detail - 1.5 * ring_edge).max(0.0) + 2e-5 * far
    };
    let mut tries: Vec<(f32, i32, i32)> = Vec::new();
    for step in 0..12 {
        let r = size as f32 * (1.05 + 0.22 * step as f32);
        for a in 0..32 {
            let t = (a as f32 + 0.5 * (step % 2) as f32) / 32.0 * std::f32::consts::TAU;
            let (dx, dy) = ((r * t.cos()).round() as i32, (r * t.sin()).round() as i32);
            tries.push((cost(dx, dy), dx, dy));
        }
    }
    tries.retain(|t| t.0 < f32::MAX);
    tries.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    tries.truncate(12);
    for t in &mut tries {
        for step in [4, 2, 1, 1] {
            for (sx, sy) in [(step, 0), (-step, 0), (0, step), (0, -step)] {
                let c = cost(t.1 + sx, t.2 + sy);
                if c < t.0 {
                    *t = (c, t.1 + sx, t.2 + sy);
                }
            }
        }
    }
    tries.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    tries.into_iter().find(|t| cells.iter().chain(&ring).all(|i| moved(*i, t.1, t.2).is_some())).map(|t| (t.1, t.2))
}

/// A smooth surface between the border colors, with the grain of the surroundings.
fn texture(win: Bounds, px: &[Px], mine: &[bool], known: &[bool], seed: u32) -> Vec<Px> {
    let (w, h, n) = (win.w(), win.h(), px.len());
    let low = masked_blur(px, |i| known[i] as u8 as f32, w, 3.0);
    let mut sys = System::new(w, h, mine.to_vec());
    sys.connect(|_, _| (1.0, [0.0; 4]));
    for i in (0..n).filter(|i| mine[*i]) {
        sys.tie(i, 1e-7, [0.5, 0.5, 0.5, 1.0]);
        for j in around(i, w, n) {
            if known[j] {
                sys.connect_known(i, 1.0, [low[j][0], low[j][1], low[j][2], px[j][3]]);
            }
        }
    }
    let mut out = vec![[0.0; 4]; n];
    sys.solve(&mut out, 5e-5, 80);
    // The grain is a sum of small pieces of the detail around the area, with random places
    // and signs. It has the same strength, colors and correlation as the original grain.
    const P: i32 = 12;
    let distance = super::region::distance_to(mine, w);
    let places: Vec<usize> = (0..n).filter(|i| known[*i] && distance[*i] < 40.0).collect();
    let cells: Vec<usize> = (0..n).filter(|i| mine[*i]).collect();
    if places.is_empty() || cells.is_empty() {
        return out;
    }
    let mut rng = Rng::new(seed as u64);
    let mut grain = vec![[0.0f32; 4]; n];
    let count = (cells.len() * 10 / (P * P) as usize).clamp(24, 400_000);
    for _ in 0..count {
        let t = cells[rng.next() as usize % cells.len()] as i32;
        let s = places[rng.next() as usize % places.len()] as i32;
        let sign = if rng.next() & 1 == 0 { 1.0 } else { -1.0 };
        let (tx, ty, sx, sy) = (t % w as i32, t / w as i32, s % w as i32, s / w as i32);
        for dy in -P / 2..P / 2 {
            for dx in -P / 2..P / 2 {
                let (u, v, a, b) = (tx + dx, ty + dy, sx + dx, sy + dy);
                let ok = |x: i32, y: i32| x >= 0 && y >= 0 && x < w as i32 && y < h as i32;
                if !ok(u, v) || !ok(a, b) {
                    continue;
                }
                let (to, from) = (v as usize * w + u as usize, b as usize * w + a as usize);
                if mine[to] && known[from] {
                    for c in 0..3 {
                        grain[to][c] += sign * (px[from][c] - low[from][c]);
                    }
                    grain[to][3] += 1.0;
                }
            }
        }
    }
    for i in cells {
        if grain[i][3] > 0.0 {
            let k = grain[i][3].sqrt();
            for c in 0..3 {
                out[i][c] = (out[i][c] + grain[i][c] / k).max(0.0);
            }
        }
    }
    out
}

pub fn open_spot(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(SPOT_SPECS, params)?;
    let from = SampleFrom::from_index(v.choice("sample"));
    let (target, dest) = with_target(session, Plane::Pixels, |session, target| Ok(sampled(session, target, from, false)))?;
    let tool = Spot {
        dest,
        cover: Tiles::new(1),
        area: Bounds::EMPTY,
        kind: [SpotKind::ContentAware, SpotKind::CreateTexture, SpotKind::ProximityMatch][v.choice("type").min(2)],
        mode: heal_mode(v.choice("mode")),
        replace: v.choice("mode") == 1,
        options: options(&v),
        seed: v.int("seed") as u32,
    };
    Ok(Opened::brush("Spot Healing Brush", target, RoundBrush::from_values(&v), tool))
}

// ---- Patch ----

pub const PATCH_SPECS: &[ParamSpec] = specs![
    [
        ParamSpec::choice("patch", "Patch", &["normal", "contentAware"], 0),
        ParamSpec::choice("mode", "Drag the", &["source", "destination"], 0),
        ParamSpec::bool("transparent", "Transparent", false),
        ParamSpec::int("structure", "Structure", Unit::None, 1, 7, 4),
        ParamSpec::int("color", "Color", Unit::None, 0, 10, 5),
        ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),
    ],
    DIFFUSION,
    [ParamSpec::choice("sample", "Sample", SAMPLE_NAMES, 0)]
];

struct Patch {
    /// The area that the user selected, with its weight.
    area: Bounds,
    cover: Vec<f32>,
    first: Option<Sample>,
    offset: (i32, i32),
    shown: Bounds,
    dest: Image,
    destination: bool,
    aware: bool,
    transparent: bool,
    structure: i32,
    color: f32,
    seed: u32,
    options: HealOptions,
}

/// How far a content-aware source can be from its preferred place for `structure` 1 to 7.
pub fn freedom(structure: i32) -> i32 {
    [160, 80, 40, 20, 10, 4, 1][(structure.clamp(1, 7) - 1) as usize]
}

impl Patch {
    /// The changed area and the offset from there to the source.
    fn place(&self) -> (Bounds, (i32, i32)) {
        let o = self.offset;
        if self.destination { (self.area.shift(o.0, o.1), (-o.0, -o.1)) } else { (self.area, o) }
    }
}

impl DragTool for Patch {
    fn drag(&mut self, target: &mut Target, session: &mut StudioSession, samples: &[Sample]) -> Result<Bounds, String> {
        let Some(last) = samples.last() else { return Ok(Bounds::EMPTY) };
        let first = *self.first.get_or_insert(samples[0]);
        self.offset = ((last.x - first.x).round() as i32, (last.y - first.y).round() as i32);
        // The preview shows the source pixels without the correction.
        let (to, from) = self.place();
        let old = self.shown;
        let before = target.before.clone();
        target.render(session, old, &|y, x0, out| before.read_row(y, x0, out))?;
        let on = to.intersect(target.canvas);
        let source = self.dest.read(on.shift(from.0, from.1));
        let cover = crop(&self.cover, to, on, 0.0);
        paint_plain(target, session, on, &cover, &source)?;
        self.shown = on;
        Ok(old.union(on))
    }

    fn finish(&mut self, target: &mut Target, session: &mut StudioSession) -> Result<Value, String> {
        let (to, from) = self.place();
        let out = json!({"offset": [self.offset.0, self.offset.1], "region": self.area.json()});
        let shown = self.shown;
        let before = target.before.clone();
        target.render(session, shown, &|y, x0, out| before.read_row(y, x0, out))?;
        if self.offset == (0, 0) {
            return Ok(out);
        }
        let area = to.grow(1).intersect(target.canvas);
        check_size(area)?;
        if area.is_empty() {
            return Ok(out);
        }
        let cover = crop(&self.cover, to, area, 0.0);
        let inside: Vec<bool> = cover.iter().map(|c| *c > LEAST).collect();
        let healed = if self.aware {
            let win = context(area, target.canvas, from.0.abs().max(from.1.abs()).min(4096));
            check_size(win)?;
            let px = self.dest.read(win);
            let hole = crop(&inside, area, win, false);
            let known: Vec<bool> = px.iter().zip(&hole).map(|(p, h)| !h && p[3] > SEEN).collect();
            let guide = Some(Guide { offset: from, freedom: freedom(self.structure) });
            let f = fill(&Fill { w: win.w(), px: &px, hole: &hole, known: &known, source: &known, guide, seed: self.seed })?;
            let mixed: Vec<Px> = f.copied.iter().zip(&f.joined).map(|(a, b)| lerp(*a, *b, self.color)).collect();
            crop(&mixed, win, area, CLEAR)
        } else {
            seamless(area, &inside, &self.dest.read(area), &self.dest.read(area.shift(from.0, from.1)), self.options, self.transparent)
        };
        // The area is the selection of this tool, so the selection must not limit it again.
        paint_plain(target, session, area, &cover, &healed)?;
        Ok(out)
    }
}

/// Paints pixels with a cover and without the selection.
pub fn paint_plain(target: &mut Target, session: &mut StudioSession, area: Bounds, cover: &[f32], px: &[Px]) -> Result<(), String> {
    let (before, lock, w) = (target.before.clone(), target.alpha_lock, area.w());
    target.render(session, area, &|y, x0, out| {
        before.read_row(y, x0, out);
        let at = (y - area.y0) as usize * w + (x0 - area.x0) as usize;
        for (i, o) in out.iter_mut().enumerate() {
            if cover[at + i] > 0.0 && px[at + i][3] > 0.0 {
                *o = over(BlendMode::Normal, *o, px[at + i], cover[at + i], lock, x0 + i as i32, y);
            }
        }
    })
}

/// The area of a tool: the polygon `region` and the selection, or one of them.
pub fn read_region(target: &Target, params: &Value) -> Result<(Bounds, Vec<f32>), String> {
    let points = parse_point_list(params, "region")?;
    if points.is_none() && target.selection().is_none() {
        return Err("Missing `region`: give a list of 3 or more points, or make a selection first".into());
    }
    let mut area = match &points {
        Some(p) => point_bounds(p, target.canvas),
        None => target.canvas,
    };
    let mut cover = match &points {
        Some(p) => polygon(p, area)?,
        None => vec![1.0; area.area()],
    };
    if target.selection().is_some() {
        let (weight, found) = selection_on(target, area);
        for (c, s) in cover.iter_mut().zip(&weight) {
            *c *= s;
        }
        cover = crop(&cover, area, found, 0.0);
        area = found;
    }
    if !cover.iter().any(|c| *c > LEAST) {
        return Err("The region has no pixels on the canvas".into());
    }
    Ok((area, cover))
}

pub fn open_patch(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(PATCH_SPECS, params)?;
    let from = SampleFrom::from_index(v.choice("sample"));
    let (target, (area, cover, dest)) = with_target(session, Plane::Pixels, |session, target| {
        let (area, cover) = read_region(target, params)?;
        Ok((area, cover, sampled(session, target, from, false)))
    })?;
    let tool = Patch {
        area,
        cover,
        first: None,
        offset: (0, 0),
        shown: Bounds::EMPTY,
        dest,
        destination: v.choice("mode") == 1,
        aware: v.choice("patch") == 1,
        transparent: v.bool("transparent"),
        structure: v.int("structure"),
        color: v.int("color") as f32 / 10.0,
        seed: v.int("seed") as u32,
        options: options(&v),
    };
    Ok(Opened::drag("Patch", target, tool))
}

// ---- Red Eye ----

pub const RED_EYE_SPECS: &[ParamSpec] = &[
    ParamSpec::float("pupilSize", "Pupil Size", Unit::Percent, 1.0, 100.0, 50.0),
    ParamSpec::float("darkenAmount", "Darken Amount", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::int("searchRadius", "Search Radius", Unit::Pixels, 4, 1000, 60),
];

/// How red a pixel is, from 0 to 1. Skin and lips have low values.
fn redness(p: Px) -> f32 {
    let other = p[1].max(p[2]);
    if p[0] <= 0.12 || p[3] <= SEEN { 0.0 } else { ((p[0] - other) / p[0]).max(0.0) * p[3] }
}

/// `retouch.redEye`: finds the red pupil near each point and makes it dark and neutral.
pub fn red_eye(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(RED_EYE_SPECS, params)?;
    let points = parse_points(params)?;
    let limit = 0.62 - 0.3 * v.float("pupilSize") / 100.0;
    let darken = v.float("darkenAmount") / 100.0;
    let reach = v.int("searchRadius");
    let (mut target, eyes) = with_target(session, Plane::Pixels, |_, target| {
        let mut eyes = Vec::new();
        for p in &points {
            let (cx, cy) = (p.x.floor() as i32, p.y.floor() as i32);
            let win = Bounds::new(cx - reach, cy - reach, cx + reach + 1, cy + reach + 1).intersect(target.canvas);
            let px = target.before.read(win);
            let red: Vec<bool> = px.iter().map(|p| redness(*p) > limit).collect();
            let w = win.w();
            // The pupil is the red group that is large and near to the point.
            let best = components(&red, w.max(1)).into_iter().filter(|c| c.cells.len() >= 4).min_by(|a, b| {
                let score = |c: &Component| {
                    let far = c
                        .cells
                        .iter()
                        .map(|i| ((i % w) as f64 + win.x0 as f64 + 0.5 - p.x).hypot((i / w) as f64 + win.y0 as f64 + 0.5 - p.y))
                        .fold(f64::MAX, f64::min);
                    far - (c.cells.len() as f64).sqrt()
                };
                score(a).total_cmp(&score(b))
            });
            let Some(c) = best else {
                return Err(format!("There is no red eye near ({}, {})", p.x, p.y));
            };
            // Fill holes: the light reflection in the eye is part of the pupil.
            let b = c.bounds.grow(1);
            let bw = b.w();
            let mut open = vec![true; b.area()];
            for i in &c.cells {
                open[((i / w) as i32 - b.y0) as usize * bw + ((i % w) as i32 - b.x0) as usize] = false;
            }
            let outside = components(&open, bw).into_iter().next().map(|c| c.cells).unwrap_or_default();
            let mut mask = vec![1.0f32; b.area()];
            outside.into_iter().for_each(|i| mask[i] = 0.0);
            let soft = masked_blur(&mask.iter().map(|m| [*m, 0.0, 0.0, 1.0]).collect::<Vec<_>>(), |_| 1.0, bw, 0.8);
            let cover: Vec<f32> = soft.iter().zip(&mask).map(|(s, m)| s[0].max(*m)).collect();
            eyes.push((b.shift(win.x0, win.y0), cover, c.cells.len()));
        }
        Ok(eyes)
    })?;
    let before = target.before.clone();
    for (area, cover, _) in &eyes {
        let on = area.intersect(target.canvas);
        let c = crop(cover, *area, on, 0.0);
        let fixed: Vec<Px> = before
            .read(on)
            .into_iter()
            .map(|p| {
                // Green and blue show the real brightness of the pupil. A reflection is bright
                // in all channels and stays.
                let y = 0.5 * (p[1] + p[2]);
                let keep = ((y - 0.5) / 0.3).clamp(0.0, 1.0);
                let k = y * (1.0 - darken * (1.0 - keep));
                [k, k, k, p[3]]
            })
            .collect();
        let merged = target.selection().is_none();
        if merged {
            paint_plain(&mut target, session, on, &c, &fixed)?
        } else {
            paint_result(&mut target, session, on, &c, &fixed, BlendMode::Normal, 1.0)?
        }
    }
    let mut out = report(target.commit(session, "Red Eye")?);
    out["eyes"] = eyes.iter().map(|(b, _, n)| json!({"area": b.json(), "pixels": n})).collect();
    Ok(out)
}
