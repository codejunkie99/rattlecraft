//! The 15 named warp styles as functions on points.
//!
//! [`WarpStyle::map`] works on any point, so other areas can bend outlines with it. The
//! function [`WarpStyle::outline`] does this for a complete path.

use std::f64::consts::{FRAC_PI_2, PI};

use super::geom::{V2, v2};
use crate::studio5::outline::{Outline, Seg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleKind {
    Arc,
    ArcLower,
    ArcUpper,
    Arch,
    Bulge,
    ShellLower,
    ShellUpper,
    Flag,
    Wave,
    Fish,
    Rise,
    Fisheye,
    Inflate,
    Squeeze,
    Twist,
}

pub const STYLE_NAMES: [&str; 15] = [
    "arc",
    "arcLower",
    "arcUpper",
    "arch",
    "bulge",
    "shellLower",
    "shellUpper",
    "flag",
    "wave",
    "fish",
    "rise",
    "fisheye",
    "inflate",
    "squeeze",
    "twist",
];

impl StyleKind {
    pub const ALL: [StyleKind; 15] = [
        StyleKind::Arc,
        StyleKind::ArcLower,
        StyleKind::ArcUpper,
        StyleKind::Arch,
        StyleKind::Bulge,
        StyleKind::ShellLower,
        StyleKind::ShellUpper,
        StyleKind::Flag,
        StyleKind::Wave,
        StyleKind::Fish,
        StyleKind::Rise,
        StyleKind::Fisheye,
        StyleKind::Inflate,
        StyleKind::Squeeze,
        StyleKind::Twist,
    ];

    pub fn name(self) -> &'static str {
        STYLE_NAMES[self as usize]
    }

    pub fn from_name(name: &str) -> Option<StyleKind> {
        STYLE_NAMES.iter().position(|n| *n == name).map(|i| Self::ALL[i])
    }
}

/// A warp style with its settings. The values are in percent, from -100 to 100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpStyle {
    pub kind: StyleKind,
    pub bend: f32,
    pub horizontal: f32,
    pub vertical: f32,
    /// Bends along the height in place of the width. A positive bend then goes to the right.
    pub upright: bool,
}

impl WarpStyle {
    pub fn new(kind: StyleKind, bend: f32) -> Self {
        Self { kind, bend, horizontal: 0.0, vertical: 0.0, upright: false }
    }

    /// Maps a point. `lo` and `hi` are the corners of the box around the complete object.
    pub fn map(&self, lo: V2, hi: V2, p: V2) -> V2 {
        let (a, b) = (((hi.x - lo.x) * 0.5).max(1e-9), ((hi.y - lo.y) * 0.5).max(1e-9));
        let c = (lo + hi) * 0.5;
        let part = |v: f32| if v.is_finite() { v.clamp(-100.0, 100.0) as f64 / 100.0 } else { 0.0 };
        let (u, v) = ((p.x - c.x) / a, (p.y - c.y) / b);
        // The distortion makes one side larger and the opposite side smaller. The factor
        // stays above zero, so the picture does not turn over.
        let taper = |k: f64, t: f64| (1.0 + 0.95 * k * t.clamp(-1.5, 1.5)).max(0.0);
        let q = v2(a * u * taper(part(self.vertical), v), b * v * taper(part(self.horizontal), u));
        let bend = part(self.bend);
        if bend == 0.0 {
            return c + q;
        }
        if self.upright {
            let r = self.bent(bend, b, a, v2(q.y, -q.x), v2(v, -u));
            c + v2(-r.y, r.x)
        } else {
            c + self.bent(bend, a, b, q, v2(u, v))
        }
    }

    /// The bend for a box with the center (0, 0) and the half size `a`, `b`. `place` is the
    /// position in the box before the distortion, from -1 to 1.
    fn bent(&self, bend: f64, a: f64, b: f64, p: V2, place: V2) -> V2 {
        let (x, y) = (p.x, p.y);
        let (u, v) = (x / a, y / b);
        // The windows are constant outside the box, so points near the edge stay in order.
        // They use the place before the distortion, so no fold line is inside the box.
        let (cu, cv) = (place.x.clamp(-1.0, 1.0), place.y.clamp(-1.0, 1.0));
        let (pu, pv) = ((FRAC_PI_2 * cu).cos(), (FRAC_PI_2 * cv).cos());
        let lower = (1.0 + cv) * 0.5;
        let upper = (1.0 - cv) * 0.5;
        let h = 2.0 * b;
        match self.kind {
            StyleKind::Arc => {
                // The horizontal lines become arcs of circles with a common center. The
                // angle is 180 degrees at full bend.
                let (sign, angle) = (bend.signum(), bend.abs() * PI);
                let r = ((2.0 * a / angle).powi(2) + b * b).sqrt();
                let phi = u * angle * 0.5;
                let y = y * sign;
                let radius = (r - y).max(0.0);
                let shift = r * (1.0 - (angle * 0.5).cos()) * 0.5;
                v2(radius * phi.sin(), sign * (r - radius * phi.cos() - shift))
            }
            StyleKind::ArcLower => v2(x, y + bend * h * pu * lower),
            StyleKind::ArcUpper => v2(x, y - bend * h * pu * upper),
            StyleKind::Arch => v2(x, y - bend * h * (pu - 0.5)),
            StyleKind::Bulge => v2(x, y * (1.0 + bend * pu)),
            StyleKind::ShellLower => v2(x * (1.0 + 0.5 * bend * cv), y + 0.5 * bend * h * pu * lower),
            StyleKind::ShellUpper => v2(x * (1.0 - 0.5 * bend * cv), y - 0.5 * bend * h * pu * upper),
            StyleKind::Flag => v2(x, y + bend * b * (PI * u).sin()),
            StyleKind::Wave => v2(x, y + 0.6 * bend * b * (PI * u).sin() * pv),
            StyleKind::Fish => v2(x, y * (1.0 - 0.9 * bend * (PI * cu).sin())),
            StyleKind::Rise => v2(x, y - bend * b * (FRAC_PI_2 * cu).sin()),
            StyleKind::Fisheye => {
                let w = ((1.0 - cu * cu) * (1.0 - cv * cv)).powi(2);
                let k = if bend > 0.0 { 1.0 + 0.8 * bend * w } else { 1.0 / (1.0 - 0.8 * bend * w) };
                v2(x * k, y * k)
            }
            StyleKind::Inflate => v2(x * (1.0 + 0.5 * bend * pv), y * (1.0 + 0.5 * bend * pu)),
            StyleKind::Squeeze => v2(x * (1.0 - 0.5 * bend * pv), y * (1.0 + 0.5 * bend * pu)),
            StyleKind::Twist => {
                let r2 = ((cu * cu + cv * cv) * 0.5).min(1.0);
                let r = v2(u, v).cmul(V2::polar(bend * FRAC_PI_2 * (1.0 - r2).powi(2)));
                v2(r.x * a, r.y * b)
            }
        }
    }

    /// Bends an outline. `bounds` is the box `(x0, y0, x1, y1)` around the complete text or
    /// shape. Straight lines become curves.
    pub fn outline(&self, bounds: (f32, f32, f32, f32), path: &Outline) -> Outline {
        let (lo, hi) = (v2(bounds.0 as f64, bounds.1 as f64), v2(bounds.2 as f64, bounds.3 as f64));
        warp_outline(path, (hi - lo).len() / 12.0, |p| self.map(lo, hi, p))
    }
}

/// Maps an outline with any smooth function. A segment longer than `piece` becomes several
/// curves. Each curve has the position and the direction of the exact result at both ends.
pub fn warp_outline(path: &Outline, piece: f64, map: impl Fn(V2) -> V2) -> Outline {
    let mut out = Outline::new();
    let (mut at, mut start) = (v2(0.0, 0.0), v2(0.0, 0.0));
    let pt = |x: f32, y: f32| v2(x as f64, y as f64);
    let curve = |c: [V2; 4], out: &mut Outline| {
        let pos = |t: f64| {
            let s = 1.0 - t;
            c[0] * (s * s * s) + c[1] * (3.0 * s * s * t) + c[2] * (3.0 * s * t * t) + c[3] * (t * t * t)
        };
        let len = (c[1] - c[0]).len() + (c[2] - c[1]).len() + (c[3] - c[2]).len();
        let n = (len / piece.max(1e-6)).ceil().clamp(1.0, 64.0) as usize;
        let e = 1e-3 / n as f64;
        let slope = |t: f64| (map(pos(t + e)) - map(pos(t - e))) * (0.5 / e);
        for i in 0..n {
            let (t0, t1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
            let (p, q) = (map(pos(t0)), map(pos(t1)));
            let k = (t1 - t0) / 3.0;
            let (a, b) = (p + slope(t0) * k, q - slope(t1) * k);
            out.cubic_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32, q.x as f32, q.y as f32);
        }
    };
    let line = |a: V2, b: V2| [a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b];
    for s in &path.segs {
        match *s {
            Seg::Move(x, y) => {
                at = pt(x, y);
                start = at;
                let p = map(at);
                out.move_to(p.x as f32, p.y as f32);
            }
            Seg::Line(x, y) => {
                curve(line(at, pt(x, y)), &mut out);
                at = pt(x, y);
            }
            Seg::Quad(cx, cy, x, y) => {
                let (c, e) = (pt(cx, cy), pt(x, y));
                curve([at, at.lerp(c, 2.0 / 3.0), e.lerp(c, 2.0 / 3.0), e], &mut out);
                at = e;
            }
            Seg::Cubic(ax, ay, bx, by, x, y) => {
                curve([at, pt(ax, ay), pt(bx, by), pt(x, y)], &mut out);
                at = pt(x, y);
            }
            Seg::Close => {
                if (at - start).len() > 1e-6 {
                    curve(line(at, start), &mut out);
                }
                at = start;
                out.close();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LO: V2 = v2(100.0, 50.0);
    const HI: V2 = v2(300.0, 130.0);

    #[test]
    fn a_bend_of_zero_changes_nothing() {
        for kind in StyleKind::ALL {
            for upright in [false, true] {
                let s = WarpStyle { upright, ..WarpStyle::new(kind, 0.0) };
                for p in [LO, HI, v2(150.0, 100.0)] {
                    assert!((s.map(LO, HI, p) - p).len() < 1e-9, "{}", kind.name());
                }
            }
            assert_eq!(StyleKind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(StyleKind::from_name("ellipse"), None);
    }

    #[test]
    fn a_small_bend_gives_a_small_change_without_a_step() {
        for kind in StyleKind::ALL {
            for bend in [0.01f32, -0.01] {
                let s = WarpStyle::new(kind, bend);
                for i in 0..=20 {
                    for j in 0..=20 {
                        let p = v2(100.0 + i as f64 * 10.0, 50.0 + j as f64 * 4.0);
                        assert!((s.map(LO, HI, p) - p).len() < 0.05, "{} {p:?}", kind.name());
                    }
                }
            }
        }
    }

    #[test]
    fn known_points_of_the_styles() {
        let at = |kind, bend, p| WarpStyle::new(kind, bend).map(LO, HI, p);
        let (top, bottom, center) = (v2(200.0, 50.0), v2(200.0, 130.0), v2(200.0, 90.0));
        let near = |a: V2, b: V2| assert!((a - b).len() < 1e-6, "{a:?} {b:?}");
        // The lower arc moves only the lower side. The upper side stays straight.
        near(at(StyleKind::ArcLower, 50.0, top), top);
        near(at(StyleKind::ArcLower, 50.0, bottom), bottom + v2(0.0, 40.0));
        near(at(StyleKind::ArcUpper, 50.0, top), top - v2(0.0, 40.0));
        near(at(StyleKind::ArcUpper, 50.0, bottom), bottom);
        near(at(StyleKind::Arch, 50.0, center), center - v2(0.0, 20.0));
        near(at(StyleKind::Arch, 50.0, v2(100.0, 90.0)), v2(100.0, 110.0));
        near(at(StyleKind::Bulge, 100.0, top), v2(200.0, 10.0));
        near(at(StyleKind::Flag, 50.0, v2(150.0, 90.0)), v2(150.0, 70.0));
        near(at(StyleKind::Rise, 100.0, v2(300.0, 90.0)), v2(300.0, 50.0));
        near(at(StyleKind::Twist, 60.0, center), center);
        near(at(StyleKind::Twist, 60.0, LO), LO);
        near(at(StyleKind::Fisheye, 80.0, HI), HI);
        // The arc keeps the length of the center line at the radius of the circle, and a full
        // bend is a half circle: the left end of the center line goes straight down.
        let a = at(StyleKind::Arc, 100.0, v2(100.0, 90.0)) - at(StyleKind::Arc, 100.0, v2(100.0, 50.0));
        assert!(a.y.abs() < 1e-6 && a.x > 0.0, "{a:?}");
        // A negative bend is the mirror image.
        for kind in [StyleKind::Arc, StyleKind::Arch, StyleKind::Rise] {
            let p = at(kind, 40.0, v2(140.0, 70.0));
            let q = at(kind, -40.0, v2(140.0, 110.0));
            near(v2(p.x, 180.0 - p.y), q);
        }
    }

    #[test]
    fn upright_styles_are_turned_and_the_distortion_makes_one_side_larger() {
        let square = (v2(0.0, 0.0), v2(100.0, 100.0));
        let flat = WarpStyle::new(StyleKind::Arch, 50.0);
        let up = WarpStyle { upright: true, ..flat };
        let p = flat.map(square.0, square.1, v2(50.0, 50.0));
        let q = up.map(square.0, square.1, v2(50.0, 50.0));
        assert!((p - v2(50.0, 25.0)).len() < 1e-9 && (q - v2(75.0, 50.0)).len() < 1e-9, "{p:?} {q:?}");
        let s = WarpStyle { horizontal: 50.0, ..WarpStyle::new(StyleKind::Arc, 0.0) };
        let height = |x: f64| s.map(square.0, square.1, v2(x, 100.0)).y - s.map(square.0, square.1, v2(x, 0.0)).y;
        assert!(height(100.0) > 140.0 && height(0.0) < 60.0);
    }

    #[test]
    fn an_outline_follows_the_exact_map() {
        let mut path = Outline::new();
        path.move_to(100.0, 50.0);
        path.line_to(300.0, 50.0);
        path.quad_to(310.0, 90.0, 300.0, 130.0);
        path.line_to(100.0, 130.0);
        path.close();
        let style = WarpStyle::new(StyleKind::Arc, 70.0);
        let out = style.outline((100.0, 50.0, 300.0, 130.0), &path);
        // Each point of the result is near the exact image of a point of the upper line.
        let exact: Vec<V2> = (0..=4000).map(|i| style.map(LO, HI, v2(100.0 + i as f64 * 0.05, 50.0))).collect();
        let mut checked = 0;
        let mut at = v2(0.0, 0.0);
        for s in &out.segs {
            match *s {
                Seg::Move(x, y) => at = v2(x as f64, y as f64),
                Seg::Cubic(ax, ay, bx, by, x, y) if checked < 11 => {
                    let c = [at, v2(ax as f64, ay as f64), v2(bx as f64, by as f64), v2(x as f64, y as f64)];
                    let mid = c[0] * 0.125 + c[1] * 0.375 + c[2] * 0.375 + c[3] * 0.125;
                    let d = exact.iter().map(|e| (*e - mid).len()).fold(f64::MAX, f64::min);
                    assert!(d < 0.05, "{d}");
                    at = c[3];
                    checked += 1;
                }
                _ => {}
            }
        }
        assert_eq!(checked, 11);
        assert!(matches!(out.segs.last(), Some(Seg::Close)));
    }
}
