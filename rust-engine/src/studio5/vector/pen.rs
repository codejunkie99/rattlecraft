//! Functions for the pen, the curvature pen, the freeform pen and the selection arrows. They
//! have no state, so the UI can call them for each mouse event.

use super::fit::{find_corners, fit_with_corners};
use super::geom::{Bounds, Pt};
use super::path::{Anchor, AnchorKind, Path, Subpath};

/// A position of a path that the mouse can hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Anchor {
        subpath: usize,
        anchor: usize,
    },
    HandleIn {
        subpath: usize,
        anchor: usize,
    },
    HandleOut {
        subpath: usize,
        anchor: usize,
    },
    Segment {
        subpath: usize,
        segment: usize,
        t: f64,
    },
    /// The filled area.
    Inside {
        subpath: usize,
    },
}

/// Finds what is at the point `p`. `selected` are the anchors that show their handles.
/// `radius` is the size of the target in document pixels.
pub fn hit(path: &Path, p: Pt, radius: f64, selected: &[(usize, usize)]) -> Option<Hit> {
    let near = |q: Pt| q.dist(p) <= radius;
    for &(subpath, anchor) in selected {
        let Some(a) = path.subpaths.get(subpath).and_then(|s| s.anchors.get(anchor)) else { continue };
        if a.has_out() && near(a.h_out) {
            return Some(Hit::HandleOut { subpath, anchor });
        }
        if a.has_in() && near(a.h_in) {
            return Some(Hit::HandleIn { subpath, anchor });
        }
    }
    let mut best: Option<(f64, Hit)> = None;
    for (subpath, s) in path.subpaths.iter().enumerate() {
        for (anchor, a) in s.anchors.iter().enumerate() {
            let d = a.p.dist(p);
            if d <= radius && best.is_none_or(|b| d < b.0) {
                best = Some((d, Hit::Anchor { subpath, anchor }));
            }
        }
    }
    if let Some((_, h)) = best {
        return Some(h);
    }
    if let Some(n) = path.nearest(p).filter(|n| n.distance <= radius) {
        return Some(Hit::Segment { subpath: n.subpath, segment: n.segment, t: n.t });
    }
    let inside = |s: &Subpath| Path::from(s.clone()).contains(p);
    (0..path.subpaths.len()).rev().find(|&i| inside(&path.subpaths[i])).map(|subpath| Hit::Inside { subpath })
}

/// Snaps a pen point to an edge of the image. The caller gives the function.
pub type Magnet<'a> = &'a dyn Fn(Pt) -> Pt;

/// Adds a point at the end of an open subpath. The drag from `p` to `handle` sets the handles.
/// A click on the first point closes the subpath.
pub fn add_point(s: &mut Subpath, p: Pt, handle: Option<Pt>, close_radius: f64, magnet: Option<Magnet>) -> bool {
    let p = magnet.map_or(p, |m| m(p));
    if s.closed {
        return false;
    }
    if s.anchors.len() > 2 && s.anchors[0].p.dist(p) <= close_radius {
        if let Some(h) = handle {
            let a = &mut s.anchors[0];
            a.h_in = a.p * 2.0 - h;
        }
        s.closed = true;
        return true;
    }
    s.anchors.push(handle.map_or(Anchor::corner(p), |h| Anchor::smooth(p, h)));
    false
}

/// The part of an anchor that a drag moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Point,
    In,
    Out,
}

/// Moves an anchor or one of its handles. With `separate` the other handle does not follow.
pub fn move_part(a: &mut Anchor, part: Part, to: Pt, separate: bool) {
    match part {
        Part::Point => {
            let d = to - a.p;
            *a = a.map(|p| p + d);
        }
        Part::In | Part::Out => {
            let other = if part == Part::In { a.h_out } else { a.h_in };
            let mut opposite = other;
            if separate {
                a.kind = AnchorKind::Corner;
            } else if a.kind == AnchorKind::Smooth {
                // The opposite handle keeps its length and stays on the same line.
                if let Some(u) = (a.p - to).unit() {
                    opposite = a.p + u * other.dist(a.p);
                }
            }
            (a.h_in, a.h_out) = if part == Part::In { (to, opposite) } else { (opposite, to) };
        }
    }
}

/// Changes a corner into a smooth point, or a smooth point into a corner without handles.
pub fn convert(s: &mut Subpath, i: usize, kind: Option<AnchorKind>) -> Result<AnchorKind, String> {
    let n = s.anchors.len();
    let a = *s.anchors.get(i).ok_or("The subpath has no such anchor")?;
    let target = kind.unwrap_or(if a.kind == AnchorKind::Smooth || a.has_in() || a.has_out() { AnchorKind::Corner } else { AnchorKind::Smooth });
    s.anchors[i] = match target {
        AnchorKind::Corner => Anchor::corner(a.p),
        AnchorKind::Smooth => {
            let before = if i > 0 {
                Some(s.anchors[i - 1].p)
            } else if s.closed {
                Some(s.anchors[n - 1].p)
            } else {
                None
            };
            let after = if i + 1 < n {
                Some(s.anchors[i + 1].p)
            } else if s.closed {
                Some(s.anchors[0].p)
            } else {
                None
            };
            smooth_through(before, a.p, after)
        }
    };
    Ok(target)
}

/// Handles for a curve that passes three points, with one third of the distances as lengths.
fn smooth_through(before: Option<Pt>, p: Pt, after: Option<Pt>) -> Anchor {
    let (Some(b), Some(a)) = (before, after) else { return Anchor::corner(p) };
    let (db, da) = (b.dist(p), a.dist(p));
    // The nearer neighbour has more influence on the direction, as on a circle.
    let dir = match ((p - b).unit(), (a - p).unit()) {
        (Some(u), Some(v)) => (u * da + v * db).unit(),
        _ => None,
    };
    match dir {
        Some(d) => Anchor { p, h_in: p - d * (db / 3.0), h_out: p + d * (da / 3.0), kind: AnchorKind::Smooth },
        None => Anchor::corner(p),
    }
}

/// Deletes an anchor. The neighbour curves become one curve with nearly the same form.
pub fn delete_anchor(s: &mut Subpath, i: usize) -> Result<(), String> {
    let n = s.anchors.len();
    if i >= n {
        return Err("The subpath has no such anchor".into());
    }
    if n > 2 && (s.closed || (i > 0 && i + 1 < n)) {
        let (k, m) = ((i + n - 1) % n, (i + 1) % n);
        let (a, b) = (s.segment(k), s.segment(i));
        if !(a.is_line() && b.is_line()) {
            let steps = || (0..=24).map(|t| t as f64 / 24.0);
            let points: Vec<Pt> = steps().map(|t| a.eval(t)).chain(steps().skip(1).map(|t| b.eval(t))).collect();
            // When one curve was split at `k`, its two parts have handles of the lengths k and
            // 1 - k at the new anchor. This gives the exact parameters of the old curve.
            let (x, y) = (a.p3.dist(a.p2), b.p0.dist(b.p1));
            let (x, y) = if x > 1e-9 && y > 1e-9 { (x, y) } else { (a.len(), b.len()) };
            let at = if x + y > 0.0 { x / (x + y) } else { 0.5 };
            let u: Vec<f64> = steps().map(|t| at * t).chain(steps().skip(1).map(|t| at + (1.0 - at) * t)).collect();
            if let Some(c) = super::fit::fit_single(&points, u, a.start_dir(), b.end_dir().map(|d| -d)) {
                s.anchors[k].h_out = c.p1;
                s.anchors[m].h_in = c.p2;
            }
        }
    }
    s.anchors.remove(i);
    Ok(())
}

/// The curvature pen: a smooth curve through all points. `corners` are the points that stay
/// corners.
pub fn curvature(points: &[Pt], corners: &[usize], closed: bool) -> Subpath {
    let n = points.len();
    let at = |i: isize| match (closed, i) {
        (true, i) => Some(points[i.rem_euclid(n as isize) as usize]),
        (false, i) => usize::try_from(i).ok().and_then(|i| points.get(i).copied()),
    };
    let anchors = (0..n)
        .map(|i| {
            if n < 3 || corners.contains(&i) { Anchor::corner(points[i]) } else { smooth_through(at(i as isize - 1), points[i], at(i as isize + 1)) }
        })
        .collect();
    Subpath::new(anchors, closed && n > 2)
}

/// The freeform pen: curves through the positions of a mouse drag.
pub fn freeform(points: &[Pt], tolerance: f64, closed: bool, magnet: Option<Magnet>) -> Subpath {
    let mut list: Vec<Pt> = Vec::with_capacity(points.len());
    for &p in points {
        let p = magnet.map_or(p, |m| m(p));
        if p.is_finite() && list.last() != Some(&p) {
            list.push(p);
        }
    }
    if list.len() < 2 {
        return Subpath::default();
    }
    if closed && list.first() == list.last() {
        list.pop();
    }
    let corners = find_corners(&list, closed, 60.0, (tolerance * 3.0).max(3.0));
    Subpath::from_curves(&fit_with_corners(&list, closed, &corners, tolerance.max(0.01)), closed)
}

/// The anchors inside a selection box.
pub fn anchors_in(path: &Path, b: Bounds) -> Vec<(usize, usize)> {
    let inside = |(si, s): (usize, &Subpath)| (0..s.anchors.len()).filter(|&i| b.contains(s.anchors[i].p)).map(|i| (si, i)).collect::<Vec<_>>();
    path.subpaths.iter().enumerate().flat_map(inside).collect()
}

#[cfg(test)]
mod tests {
    use super::super::geom::pt;
    use super::*;

    #[test]
    fn drawing_with_the_pen() {
        let mut s = Subpath::default();
        assert!(!add_point(&mut s, pt(0.0, 0.0), None, 3.0, None));
        assert!(!add_point(&mut s, pt(50.0, 0.0), Some(pt(60.0, 10.0)), 3.0, None));
        assert!(!add_point(&mut s, pt(50.4, 49.7), None, 3.0, Some(&|p: Pt| pt(p.x.round(), p.y.round()))));
        assert_eq!(s.anchors[1].h_in, pt(40.0, -10.0));
        assert_eq!(s.anchors[2].p, pt(50.0, 50.0));
        assert!(add_point(&mut s, pt(1.0, 1.0), None, 3.0, None));
        assert!(s.closed && s.anchors.len() == 3);
        let p = Path::from(s);
        assert_eq!(hit(&p, pt(50.5, 0.5), 2.0, &[]), Some(Hit::Anchor { subpath: 0, anchor: 1 }));
        assert_eq!(hit(&p, pt(59.0, 10.0), 2.0, &[(0, 1)]), Some(Hit::HandleOut { subpath: 0, anchor: 1 }));
        assert!(matches!(hit(&p, pt(25.0, 25.5), 2.0, &[]), Some(Hit::Segment { segment: 2, .. })));
        assert_eq!(hit(&p, pt(45.0, 25.0), 2.0, &[]), Some(Hit::Inside { subpath: 0 }));
        assert_eq!(hit(&p, pt(500.0, 25.0), 2.0, &[]), None);
        assert_eq!(anchors_in(&p, Bounds::new(40.0, -5.0, 60.0, 5.0)), vec![(0, 1)]);
    }

    #[test]
    fn handles_follow_or_stay() {
        let mut a = Anchor::smooth(pt(10.0, 10.0), pt(20.0, 10.0));
        move_part(&mut a, Part::Out, pt(10.0, 30.0), false);
        assert_eq!((a.h_in, a.kind), (pt(10.0, 0.0), AnchorKind::Smooth));
        move_part(&mut a, Part::Out, pt(15.0, 15.0), true);
        assert_eq!((a.h_in, a.kind), (pt(10.0, 0.0), AnchorKind::Corner));
        move_part(&mut a, Part::Point, pt(11.0, 12.0), false);
        assert_eq!((a.p, a.h_out), (pt(11.0, 12.0), pt(16.0, 17.0)));
    }

    #[test]
    fn convert_delete_and_curvature() {
        let mut s = Path::rect(0.0, 0.0, 30.0, 30.0).subpaths.remove(0);
        assert_eq!(convert(&mut s, 0, None).unwrap(), AnchorKind::Smooth);
        assert!(s.anchors[0].has_in() && s.anchors[0].has_out());
        assert_eq!(convert(&mut s, 0, None).unwrap(), AnchorKind::Corner);
        assert!(!s.anchors[0].has_in());
        assert!(convert(&mut s, 9, None).is_err() && delete_anchor(&mut s, 9).is_err());
        // Deleting an anchor that `insert` added gives nearly the old curve.
        let old = Path::ellipse(pt(0.0, 0.0), 50.0, 30.0);
        let mut new = old.clone();
        new.subpaths[0].insert(1, 0.4);
        delete_anchor(&mut new.subpaths[0], 2).unwrap();
        assert!(new.subpaths[0].flatten(0.1).iter().all(|&p| old.nearest(p).unwrap().distance < 1e-3));
        // An anchor that was not on one curve before: the new curve is the best single curve.
        // One curve for half of a circle is at most 1.9 % of the radius away from it.
        let mut half = Path::ellipse(pt(0.0, 0.0), 50.0, 50.0);
        delete_anchor(&mut half.subpaths[0], 1).unwrap();
        assert_eq!(half.anchor_count(), 3);
        let far = half.subpaths[0].flatten(0.01).iter().map(|p| (p.len() - 50.0).abs()).fold(0.0, f64::max);
        assert!(far < 0.95, "{far}");
        // Points on a circle give nearly a circle.
        let points: Vec<Pt> = (0..8).map(|i| Pt::from_angle(i as f64 * std::f64::consts::FRAC_PI_4) * 100.0).collect();
        let c = curvature(&points, &[], true);
        assert!(c.flatten(0.1).iter().all(|p| (p.len() - 100.0).abs() < 1.5));
        assert_eq!(curvature(&points, &[2], true).anchors[2].kind, AnchorKind::Corner);
        let drag: Vec<Pt> = (0..200).map(|i| pt(i as f64, (i as f64 / 30.0).sin() * 20.0)).collect();
        let f = freeform(&drag, 1.0, false, None);
        assert!(f.anchors.len() < 12, "{}", f.anchors.len());
        assert!(freeform(&[], 1.0, false, None).anchors.is_empty() && curvature(&[], &[], true).anchors.is_empty());
    }
}
