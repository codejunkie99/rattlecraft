//! Strokes as areas: caps, joins, dashes, alignment, variable width and arrowheads.
//!
//! The outline of a stroke is a set of small closed contours that all run in the same
//! direction. They can overlap. The nonzero rule fills them correctly, and the Boolean engine
//! joins them when a stroke becomes a path.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::boolean::{boolean, unite};
use super::geom::{Cubic, Pt, arc_cubics};
use super::path::{FillRule, Path, PathOp, Subpath};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    #[default]
    Center,
    Inside,
    Outside,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StrokeStyle {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    /// The largest ratio of the miter length to the width.
    pub miter_limit: f64,
    /// Lengths of dashes and gaps in pixels. An odd number of values repeats two times.
    pub dashes: Vec<f64>,
    pub dash_offset: f64,
    pub align: Align,
    /// Points of a width profile: position 0..1 along the path and a factor for the width.
    pub profile: Vec<(f64, f64)>,
    /// Arrowhead length as a factor of the width. 0 gives no arrowhead.
    pub arrow_start: f64,
    pub arrow_end: f64,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 10.0,
            dashes: Vec::new(),
            dash_offset: 0.0,
            align: Align::Center,
            profile: Vec::new(),
            arrow_start: 0.0,
            arrow_end: 0.0,
        }
    }
}

/// Limit for the dashes of one path.
const MAX_DASHES: usize = 100_000;

/// A part of a path that gets one stroke.
struct Run {
    curves: Vec<Cubic>,
    closed: bool,
    /// The point and direction of a dash without a length.
    dot: Option<(Pt, Pt)>,
}

/// The contours of a centered stroke with the full width `style.width`.
pub fn outline(path: &Path, style: &StrokeStyle) -> Path {
    let h = style.width * 0.5;
    let mut out: Vec<Vec<Cubic>> = Vec::new();
    if !(h > 0.0 && h.is_finite()) {
        return Path::new();
    }
    for s in &path.subpaths {
        let curves: Vec<Cubic> = s.curves().into_iter().filter(|c| c.extent() > 1e-9).collect();
        if curves.is_empty() {
            if let Some(a) = s.anchors.first() {
                cap_dot(a.p, Pt { x: 1.0, y: 0.0 }, h, style.cap, &mut out);
            }
            continue;
        }
        let mut runs = vec![Run { curves, closed: s.closed, dot: None }];
        if !s.closed {
            trim_for_arrows(&mut runs[0], style, &mut out);
        }
        if !style.dashes.is_empty() {
            runs = runs.iter().flat_map(|r| dash(r, &style.dashes, style.dash_offset)).collect();
        }
        for r in &runs {
            if let Some((p, d)) = r.dot {
                cap_dot(p, d, h, style.cap, &mut out);
            } else if style.profile.len() > 1 {
                variable(r, h, &style.profile, style.cap, &mut out);
            } else {
                stroke_run(r, h, style, &mut out);
            }
        }
    }
    contours(out)
}

fn contours(list: Vec<Vec<Cubic>>) -> Path {
    let mut subpaths: Vec<Subpath> = list
        .into_iter()
        .map(|c| {
            let mut s = Subpath::from_curves(&c, true);
            // All contours run in the same direction, so overlaps never cancel.
            if s.area() < 0.0 {
                s.reverse();
            }
            s
        })
        .collect();
    if let Some(s) = subpaths.first_mut() {
        s.op = Some(PathOp::Combine);
    }
    Path { subpaths, rule: FillRule::NonZero }
}

/// The parts that draw a stroke with its alignment: the outline, and the area that limits it.
pub fn aligned(path: &Path, style: &StrokeStyle) -> Result<(Path, Option<(Path, PathOp)>), String> {
    if style.align == Align::Center || !path.subpaths.iter().any(|s| s.closed) {
        return Ok((outline(path, style), None));
    }
    let wide = StrokeStyle { width: style.width * 2.0, align: Align::Center, ..style.clone() };
    let area = unite(path)?;
    let op = if style.align == Align::Inside { PathOp::Intersect } else { PathOp::Subtract };
    Ok((outline(path, &wide), Some((area, op))))
}

/// Joins the pieces of a stroke. Neighbours in the list are neighbours on the path. So small groups come first: their inner
/// edges go away early, and the last union has only the edges at the border.
fn unite_pieces(band: Path) -> Result<Path, String> {
    const GROUP: usize = 24;
    if band.subpaths.len() <= GROUP * 4 {
        return unite(&band);
    }
    let whole = |subpaths: Vec<Subpath>| unite(&Path { subpaths, rule: FillRule::NonZero });
    let grouped = || -> Result<Path, String> {
        let mut list: Vec<Path> = band.subpaths.par_chunks(GROUP).map(|c| whole(c.to_vec())).collect::<Result<_, _>>()?;
        while list.len() > 1 {
            list = list.par_chunks(4).map(|c| whole(c.iter().flat_map(|p| p.subpaths.iter().cloned()).collect())).collect::<Result<_, _>>()?;
        }
        Ok(list.pop().unwrap_or_else(Path::new))
    };
    grouped().or_else(|_| unite(&band))
}

/// The parts of [`aligned`] for a drawing. A thick stroke on tight curves has very many pieces above each other, and the union is
/// then faster than a drawing of all pieces.
pub fn drawn(path: &Path, style: &StrokeStyle) -> Result<(Path, Option<(Path, PathOp)>), String> {
    let (band, limit) = aligned(path, style)?;
    if band.subpaths.len() < 8000 {
        return Ok((band, limit));
    }
    let one = unite_pieces(band.clone()).unwrap_or(band);
    Ok((one, limit))
}

/// The stroke as a path without overlaps.
pub fn to_path(path: &Path, style: &StrokeStyle) -> Result<Path, String> {
    let (band, limit) = aligned(path, style)?;
    let band = unite_pieces(band)?;
    match limit {
        Some((area, op)) => boolean(&band, &area, op),
        None => Ok(band),
    }
}

/// Makes a closed area larger (positive distance) or smaller (negative distance).
pub fn offset(path: &Path, distance: f64, join: Join) -> Result<Path, String> {
    let style = StrokeStyle { width: distance.abs() * 2.0, join, ..Default::default() };
    let mut closed = path.clone();
    for s in &mut closed.subpaths {
        s.close(1e-9);
    }
    if distance == 0.0 {
        return unite(&closed);
    }
    let area = unite(&closed)?;
    boolean(&area, &unite_pieces(outline(&area, &style))?, if distance > 0.0 { PathOp::Combine } else { PathOp::Subtract })
}

fn left(d: Pt) -> Pt {
    d.perp()
}

fn cap_dot(p: Pt, d: Pt, h: f64, cap: Cap, out: &mut Vec<Vec<Cubic>>) {
    match cap {
        Cap::Butt => {}
        Cap::Round => out.push(arc_cubics(p, h, h, 0.0, 0.0, std::f64::consts::TAU)),
        Cap::Square => {
            let (u, n) = (d * h, left(d) * h);
            out.push(polygon(&[p - u - n, p + u - n, p + u + n, p - u + n]));
        }
    }
}

fn polygon(p: &[Pt]) -> Vec<Cubic> {
    (0..p.len()).filter(|&i| p[i] != p[(i + 1) % p.len()]).map(|i| Cubic::line(p[i], p[(i + 1) % p.len()])).collect()
}

fn stroke_run(run: &Run, h: f64, style: &StrokeStyle, out: &mut Vec<Vec<Cubic>>) {
    for c in &run.curves {
        band(c, h, out);
    }
    let n = run.curves.len();
    let joints = if run.closed { n } else { n - 1 };
    for i in 0..joints {
        let (a, b) = (&run.curves[i], &run.curves[(i + 1) % n]);
        if let (Some(d0), Some(d1)) = (a.end_dir(), b.start_dir()) {
            join(a.p3, d0, d1, h, style.join, style.miter_limit, out);
        }
    }
    if !run.closed {
        let (a, b) = (&run.curves[0], &run.curves[n - 1]);
        if let Some(d) = a.start_dir() {
            cap(a.p0, -d, h, style.cap, out);
        }
        if let Some(d) = b.end_dir() {
            cap(b.p3, d, h, style.cap, out);
        }
    }
}

/// A cap at the point `p`. The direction `d` points away from the line.
fn cap(p: Pt, d: Pt, h: f64, cap: Cap, out: &mut Vec<Vec<Cubic>>) {
    let n = left(d) * h;
    match cap {
        Cap::Butt => {}
        Cap::Square => out.push(polygon(&[p - n, p - n + d * h, p + n + d * h, p + n])),
        Cap::Round => {
            let mut c = arc_cubics(p, h, h, 0.0, (-n).angle(), std::f64::consts::PI);
            let (a, b) = (c[0].p0, c[c.len() - 1].p3);
            c.push(Cubic::line(b, a));
            out.push(c);
        }
    }
}

fn join(p: Pt, d0: Pt, d1: Pt, h: f64, join: Join, limit: f64, out: &mut Vec<Vec<Cubic>>) {
    let (cross, dot) = (d0.cross(d1), d0.dot(d1));
    if dot > 0.0 && cross.abs() < 1e-7 {
        return;
    }
    // The gap is on the outer side of the turn.
    let s = if cross >= 0.0 { -h } else { h };
    let (a, b) = (p + left(d0) * s, p + left(d1) * s);
    if join == Join::Round {
        let sweep = cross.atan2(dot);
        let sweep = if sweep == 0.0 { std::f64::consts::PI } else { sweep };
        let mut c = vec![Cubic::line(p, a)];
        c.extend(arc_cubics(p, h, h, 0.0, (a - p).angle(), sweep));
        c.push(Cubic::line(b, p));
        out.push(c);
        return;
    }
    let ratio = if dot > -1.0 + 1e-12 { (2.0 / (1.0 + dot)).sqrt() } else { f64::INFINITY };
    if join == Join::Miter && ratio <= limit {
        let tip = p + (left(d0) + left(d1)) * (s / (1.0 + dot));
        out.push(polygon(&[p, a, tip, b]));
    } else {
        out.push(polygon(&[p, a, b]));
    }
}

/// The largest distance between a tight curve and the straight pieces that replace it, in pixels.
const STRAIGHT: f64 = 5e-3;

/// The area that a line of length 2h covers when it moves along a curve.
fn band(c: &Cubic, h: f64, out: &mut Vec<Vec<Cubic>>) {
    let tolerance = 1e-3f64.min(h * 1e-2).max(1e-6);
    let straight = STRAIGHT.min(h * 1e-2).max(1e-6);
    let mut stack = vec![(*c, 0u32)];
    while let Some((c, depth)) = stack.pop() {
        let (Some(d0), Some(d1)) = (c.start_dir(), c.end_dir()) else { continue };
        if c.is_line() {
            let (a, b) = (left(d0) * h, c);
            out.push(polygon(&[b.p0 - a, b.p3 - a, b.p3 + a, b.p0 + a]));
            continue;
        }
        let tight = (0..=4).any(|i| c.curvature(i as f64 * 0.25).abs() * h > 0.9);
        let turn = d0.cross(d1).atan2(d0.dot(d1)).abs();
        let small = c.extent() < h * 0.02 || c.extent() < 1e-3;
        // The outer side of a straight piece is `h turn^2 / 8` below the exact edge. A loop has the same direction at both ends,
        // so the complete turn is the sum of its parts.
        let bend = || -> f64 {
            let d: Vec<Pt> = (0..=4).filter_map(|i| c.dir(i as f64 * 0.25)).collect();
            d.windows(2).map(|w| w[0].cross(w[1]).atan2(w[0].dot(w[1])).abs()).sum()
        };
        let flat = tight && c.flat_steps(straight) == 1 && h * bend().powi(2) / 8.0 <= straight;
        if flat || small && (tight || depth >= 14) || depth >= 18 {
            // The inner side of a tight curve turns back. Straight parts with a wedge between
            // them cover the same area without a contour that runs backwards.
            let n = if flat { 1 } else { ((turn / 0.1).ceil() as usize).clamp(1, 32) };
            for i in 0..n {
                let (t0, t1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
                let (a, b) = (c.eval(t0), c.eval(t1));
                let Some(d) = (b - a).unit() else { continue };
                let w = left(d) * h;
                out.push(polygon(&[a - w, b - w, b + w, a + w]));
                for (p, e, f) in [(a, c.dir(t0).unwrap_or(d), d), (b, d, c.dir(t1).unwrap_or(d))] {
                    join(p, e, f, h, Join::Bevel, 1.0, out);
                }
            }
            continue;
        }
        if !tight && turn < 0.9 {
            let (k0, k1) = (c.curvature(0.0), c.curvature(1.0));
            let side = |s: f64| {
                let (a, b) = (c.p0 + left(d0) * s, c.p3 + left(d1) * s);
                Cubic::new(a, a + (c.p1 - c.p0) * (1.0 - s * k0), b - (c.p3 - c.p2) * (1.0 - s * k1), b)
            };
            let (r, l) = (side(-h), side(h));
            let good = [0.2, 0.5, 0.8].iter().all(|&t| {
                let p = c.eval(t);
                let n = left(c.dir(t).unwrap_or(d0));
                ((r.eval(t) - p).dot(n) + h).abs() < tolerance && ((l.eval(t) - p).dot(n) - h).abs() < tolerance
            });
            if good {
                out.push(vec![r, Cubic::line(r.p3, l.p3), l.reversed(), Cubic::line(l.p0, r.p0)]);
                continue;
            }
        }
        let (a, b) = c.split(0.5);
        stack.push((b, depth + 1));
        stack.push((a, depth + 1));
    }
}

/// A stroke with a width that changes along the path.
fn variable(run: &Run, h: f64, profile: &[(f64, f64)], end: Cap, out: &mut Vec<Vec<Cubic>>) {
    let total: f64 = run.curves.iter().map(Cubic::len).sum();
    let factor = |s: f64| {
        let i = profile.partition_point(|p| p.0 <= s);
        match (i.checked_sub(1).map(|k| profile[k]), profile.get(i)) {
            (Some(a), Some(b)) => a.1 + (b.1 - a.1) * ((s - a.0) / (b.0 - a.0).max(1e-12)),
            (Some(a), None) => a.1,
            (None, Some(b)) => b.1,
            _ => 1.0,
        }
        .max(0.0)
            * h
    };
    let mut before = 0.0;
    for c in &run.curves {
        let steps = c.flat_steps(0.005).max((c.len() / 2.0).ceil() as usize).clamp(2, 2000);
        let length = c.len();
        for i in 0..steps {
            let (t0, t1) = (i as f64 / steps as f64, (i + 1) as f64 / steps as f64);
            let (a, b) = (c.eval(t0), c.eval(t1));
            let (Some(d0), Some(d1)) = (c.dir(t0), c.dir(t1)) else { continue };
            let at = |t: f64| factor((before + if c.is_line() { length * t } else { c.len_between(0.0, t) }) / total.max(1e-12));
            let (u, v) = (left(d0) * at(t0), left(d1) * at(t1));
            out.push(polygon(&[a - u, b - v, b + v, a + u]));
        }
        before += length;
    }
    for w in run.curves.windows(2) {
        if let (Some(d0), Some(d1)) = (w[0].end_dir(), w[1].start_dir()) {
            join(w[0].p3, d0, d1, factor(0.5), Join::Round, 1.0, out);
        }
    }
    if let (false, Some(a), Some(b)) = (run.closed, run.curves.first(), run.curves.last()) {
        if let (Some(d0), Some(d1)) = (a.start_dir(), b.end_dir()) {
            cap(a.p0, -d0, factor(0.0), end, out);
            cap(b.p3, d1, factor(1.0), end, out);
        }
    }
}

/// Adds the arrowheads and makes the line shorter, so its end does not show at the tip.
fn trim_for_arrows(run: &mut Run, style: &StrokeStyle, out: &mut Vec<Vec<Cubic>>) {
    for (factor, end) in [(style.arrow_start, false), (style.arrow_end, true)] {
        if !(factor > 0.0 && factor.is_finite()) {
            continue;
        }
        let total: f64 = run.curves.iter().map(Cubic::len).sum();
        let size = (style.width * factor).min(total * 0.9);
        let path = Path::from(Subpath::from_curves(&run.curves, false));
        let (tip, base) = if end { (total, total - size) } else { (0.0, size) };
        let (Some(tip), Some(base)) = (path.point_at(tip), path.point_at(base)) else { continue };
        let Some(d) = (tip.point - base.point).unit() else { continue };
        let n = left(d) * size * 0.6;
        out.push(polygon(&[tip.point, base.point + n, base.point - n]));
        // Keep a small overlap between the line and the arrowhead.
        let keep = size * 0.9;
        run.curves = if end { part(&run.curves, 0.0, total - keep) } else { part(&run.curves, keep, total) };
    }
}

/// The part of a chain of curves between two distances.
fn part(curves: &[Cubic], from: f64, to: f64) -> Vec<Cubic> {
    let mut out = Vec::new();
    let mut at = 0.0;
    for c in curves {
        let l = c.len();
        let (a, b) = ((from - at).max(0.0), (to - at).min(l));
        if b > a && l > 0.0 {
            let (t0, t1) = (if a <= 0.0 { 0.0 } else { c.t_at_len(a) }, if b >= l { 1.0 } else { c.t_at_len(b) });
            if t1 > t0 {
                out.push(if c.is_line() { Cubic::line(c.eval(t0), c.eval(t1)) } else { c.sub(t0, t1) });
            }
        }
        at += l;
    }
    out
}

fn dash(run: &Run, pattern: &[f64], offset: f64) -> Vec<Run> {
    let mut pattern: Vec<f64> = pattern.iter().map(|d| if d.is_finite() { d.max(0.0) } else { 0.0 }).collect();
    if pattern.len() % 2 == 1 {
        pattern.extend_from_within(..);
    }
    let period: f64 = pattern.iter().sum();
    let total: f64 = run.curves.iter().map(Cubic::len).sum();
    let whole = || vec![Run { curves: run.curves.clone(), closed: run.closed, dot: None }];
    if period <= 1e-6 || total / period * pattern.len() as f64 > MAX_DASHES as f64 {
        return whole();
    }
    let mut phase = if offset.is_finite() { offset.rem_euclid(period) } else { 0.0 };
    let mut i = 0;
    while phase >= pattern[i] && phase > 0.0 {
        phase -= pattern[i];
        i = (i + 1) % pattern.len();
    }
    let mut ranges: Vec<(f64, f64)> = Vec::new();
    let mut at = -phase;
    while at < total {
        let next = at + pattern[i];
        if i % 2 == 0 && next >= 0.0 {
            ranges.push((at.max(0.0), next.min(total)));
        }
        at = next;
        i = (i + 1) % pattern.len();
    }
    // On a closed path the dash over the start point is one dash.
    let mut wrap = None;
    if run.closed && ranges.len() > 1 && ranges[0].0 <= 0.0 && ranges[ranges.len() - 1].1 >= total {
        wrap = Some((ranges.pop().unwrap_or_default(), ranges.remove(0)));
    } else if run.closed && ranges.len() == 1 && ranges[0] == (0.0, total) {
        return whole();
    }
    let path = Path::from(Subpath::from_curves(&run.curves, false));
    let mut out: Vec<Run> = ranges
        .into_iter()
        .map(|(a, b)| {
            let dot = (b - a <= 1e-9).then(|| path.point_at(a).map(|p| (p.point, p.direction))).flatten();
            Run { curves: part(&run.curves, a, b), closed: false, dot }
        })
        .collect();
    if let Some((last, first)) = wrap {
        let mut curves = part(&run.curves, last.0, last.1);
        curves.extend(part(&run.curves, first.0, first.1));
        out.push(Run { curves, closed: false, dot: None });
    }
    out.retain(|r| !r.curves.is_empty() || r.dot.is_some());
    out
}

#[cfg(test)]
mod tests {
    use super::super::geom::{Matrix, pt};
    use super::*;
    use crate::studio5::outline::Window;

    fn area(p: &Path) -> f64 {
        p.subpaths.iter().map(Subpath::area).sum()
    }

    fn style(width: f64, cap: Cap, join: Join) -> StrokeStyle {
        StrokeStyle { width, cap, join, ..Default::default() }
    }

    #[test]
    fn caps_and_joins_have_the_correct_area() {
        let line = Path::from_svg("M10 10 H30").unwrap();
        for (cap, extra) in [(Cap::Butt, 0.0), (Cap::Square, 16.0), (Cap::Round, std::f64::consts::PI * 4.0)] {
            let p = to_path(&line, &style(4.0, cap, Join::Miter)).unwrap();
            assert!((area(&p) - 80.0 - extra).abs() < 0.01, "{cap:?} {}", area(&p));
        }
        let corner = Path::from_svg("M10 30 H30 V10").unwrap();
        for (join, extra) in [(Join::Miter, 4.0), (Join::Bevel, 2.0), (Join::Round, std::f64::consts::PI)] {
            // Two bars of 20 x 4 with a common square of 2 x 2, and the corner outside.
            let p = to_path(&corner, &style(4.0, Cap::Butt, join)).unwrap();
            assert!((area(&p) - 156.0 - extra).abs() < 0.01, "{join:?} {}", area(&p));
        }
        // The miter limit changes a sharp corner into a bevel.
        let sharp = Path::from_svg("M10 10 L40 12 L10 14").unwrap();
        let long = to_path(&sharp, &StrokeStyle { width: 2.0, miter_limit: 100.0, ..Default::default() }).unwrap();
        let short = to_path(&sharp, &StrokeStyle { width: 2.0, miter_limit: 4.0, ..Default::default() }).unwrap();
        assert!(long.bounds().unwrap().x1 > 50.0 && short.bounds().unwrap().x1 < 42.0);
    }

    #[test]
    fn a_stroked_circle_is_a_ring() {
        let c = Path::ellipse(pt(50.0, 50.0), 30.0, 30.0);
        for (align, inner, outer) in [(Align::Center, 25.0, 35.0), (Align::Inside, 20.0, 30.0), (Align::Outside, 30.0, 40.0)] {
            let p = to_path(&c, &StrokeStyle { width: 10.0, align, ..Default::default() }).unwrap();
            let expected = std::f64::consts::PI * (outer * outer - inner * inner);
            assert!((area(&p) - expected).abs() < expected * 1e-3, "{align:?}: {} {expected}", area(&p));
            assert_eq!(p.subpaths.len(), 2);
            assert!(p.anchor_count() < 60, "{} points", p.anchor_count());
        }
    }

    #[test]
    fn dashes_and_dots() {
        let line = Path::from_svg("M0 10 H100").unwrap();
        let p = to_path(&line, &StrokeStyle { width: 2.0, dashes: vec![10.0, 5.0], ..Default::default() }).unwrap();
        assert_eq!(p.subpaths.len(), 7);
        assert!((area(&p) - 140.0).abs() < 1e-6);
        let p = to_path(&line, &StrokeStyle { width: 2.0, dashes: vec![10.0, 5.0], dash_offset: 12.0, ..Default::default() }).unwrap();
        assert!((p.bounds().unwrap().x0 - 3.0).abs() < 1e-9);
        let p = to_path(&line, &StrokeStyle { width: 4.0, cap: Cap::Round, dashes: vec![0.0, 10.0], ..Default::default() }).unwrap();
        // The dash rules of SVG 2: a dash that would start at the end of the path does not exist.
        // The dots are at 0, 10 … 90, and a longer line also has the dot at 100.
        assert_eq!(p.subpaths.len(), 10);
        let b = p.bounds().unwrap();
        assert!((b.x0 + 2.0).abs() < 1e-9 && (b.x1 - 92.0).abs() < 1e-9, "{b:?}");
        let longer = Path::from_svg("M0 10 H100.5").unwrap();
        let p = to_path(&longer, &StrokeStyle { width: 4.0, cap: Cap::Round, dashes: vec![0.0, 10.0], ..Default::default() }).unwrap();
        assert_eq!(p.subpaths.len(), 11);
        // A dash over the start of a closed path is one piece.
        let square = Path::rect(0.0, 0.0, 40.0, 40.0);
        let p = to_path(&square, &StrokeStyle { width: 2.0, dashes: vec![20.0, 20.0], dash_offset: 10.0, ..Default::default() }).unwrap();
        assert_eq!(p.subpaths.len(), 4);
    }

    #[test]
    fn a_thick_stroke_of_small_letters_has_few_pieces_and_the_same_area_as_a_path() {
        // Six small letters with tight curves, and a stroke that is wider than their radius.
        let text: String =
            (0..6).map(|i| format!("M{x} 20 C{x} 11 {b} 11 {b} 20 C{b} 29 {x} 29 {x} 20 Z", x = 20 + i * 14, b = 29 + i * 14)).collect();
        let path = Path::from_svg(&text).unwrap();
        for width in [2.0, 9.0, 24.0] {
            let st = StrokeStyle { width, ..Default::default() };
            let pieces = outline(&path, &st);
            assert!(pieces.subpaths.len() < 4000, "{width}: {}", pieces.subpaths.len());
            let one = to_path(&path, &st).unwrap();
            let window = Window { x: 0, y: 0, w: 130, h: 44 };
            let (a, b) = (pieces.coverage(Matrix::IDENTITY, window), one.coverage(Matrix::IDENTITY, window));
            let largest = a.iter().zip(&b).map(|(p, q)| (p - q).abs()).fold(0.0, f32::max);
            assert!(largest < 0.006, "{width}: {largest}");
            assert!(a.iter().sum::<f32>() > 6.0 * 28.0 * 2.0_f32.min(width as f32) * 0.9);
        }
    }

    #[test]
    fn offset_changes_the_size() {
        let r = Path::rect(10.0, 10.0, 40.0, 20.0);
        let big = offset(&r, 5.0, Join::Miter).unwrap();
        assert_eq!((area(&big), big.anchor_count()), (50.0 * 30.0, 4));
        let small = offset(&r, -5.0, Join::Miter).unwrap();
        assert!((area(&small) - 300.0).abs() < 1e-6);
        assert!(offset(&r, -11.0, Join::Miter).unwrap().is_empty());
        let round = offset(&r, 5.0, Join::Round).unwrap();
        assert!((area(&round) - (800.0 + 600.0 + std::f64::consts::PI * 25.0)).abs() < 0.05);
    }

    #[test]
    fn a_tight_curve_and_unusual_values_give_no_hole() {
        // The width is larger than the radius of the curve.
        let p = Path::from_svg("M10 40 C10 10 14 10 14 40").unwrap();
        let s = style(20.0, Cap::Round, Join::Round);
        let q = to_path(&p, &s).unwrap();
        for i in 0..=20 {
            assert!(q.contains(p.point_at(p.len() * i as f64 / 20.0).unwrap().point));
        }
        assert_eq!(q.subpaths.len(), 1);
        for w in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(outline(&p, &style(w, Cap::Round, Join::Round)).is_empty());
        }
        let _ = outline(&p, &StrokeStyle { width: 3.0, dashes: vec![0.0, 0.0], ..Default::default() });
        let _ = outline(&p, &StrokeStyle { width: 3.0, dashes: vec![f64::NAN], ..Default::default() });
        let arrow = to_path(&Path::from_svg("M0 0 H100").unwrap(), &StrokeStyle { width: 4.0, arrow_end: 4.0, ..Default::default() }).unwrap();
        assert_eq!(arrow.bounds().unwrap().x1, 100.0);
        assert!(arrow.bounds().unwrap().h() > 15.0);
        let wedge =
            to_path(&Path::from_svg("M0 0 H100").unwrap(), &StrokeStyle { width: 10.0, profile: vec![(0.0, 0.0), (1.0, 1.0)], ..Default::default() })
                .unwrap();
        assert!((area(&wedge) - 500.0).abs() < 1.0);
    }
}
