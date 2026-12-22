//! Live shapes: their parameters stay editable, and the path comes from the parameters.

use serde::{Deserialize, Serialize};

use super::geom::{Cubic, Matrix, Pt, arc_cubics, pt};
use super::library;
use super::path::{Anchor, Path, Subpath};
use super::stroke::{Cap, StrokeStyle, outline};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Shape {
    /// `radii`: top left, top right, bottom right, bottom left.
    Rectangle {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radii: [f64; 4],
    },
    Ellipse {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    },
    Triangle {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radius: f64,
    },
    /// A regular polygon, or a star when `ratio` is below 1. `ratio` is the inner radius
    /// divided by the outer radius.
    Polygon {
        cx: f64,
        cy: f64,
        radius: f64,
        sides: u32,
        rotation: f64,
        ratio: f64,
        corner_radius: f64,
        smooth_indents: bool,
    },
    /// `arrow_start` and `arrow_end` are the arrowhead lengths as factors of the width.
    Line {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        width: f64,
        arrow_start: f64,
        arrow_end: f64,
    },
    /// A shape of the library, stretched into a box.
    Custom {
        name: String,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    },
    Path {
        path: Path,
    },
}

impl Shape {
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Rectangle { .. } => "rectangle",
            Shape::Ellipse { .. } => "ellipse",
            Shape::Triangle { .. } => "triangle",
            Shape::Polygon { ratio, .. } => {
                if *ratio < 1.0 {
                    "star"
                } else {
                    "polygon"
                }
            }
            Shape::Line { .. } => "line",
            Shape::Custom { .. } => "custom",
            Shape::Path { .. } => "path",
        }
    }

    pub fn path(&self) -> Result<Path, String> {
        let p = match self {
            Shape::Rectangle { x, y, w, h, radii } => rounded_rect(*x, *y, *w, *h, *radii),
            Shape::Ellipse { x, y, w, h } => Path::ellipse(pt(x + w * 0.5, y + h * 0.5), w * 0.5, h * 0.5),
            Shape::Triangle { x, y, w, h, radius } => round_corners(&[pt(x + w * 0.5, *y), pt(x + w, y + h), pt(*x, y + h)], |_| *radius).into(),
            Shape::Polygon { cx, cy, radius, sides, rotation, ratio, corner_radius, smooth_indents } => {
                let n = (*sides).clamp(3, 1000) as usize;
                let star = *ratio < 1.0;
                let count = if star { n * 2 } else { n };
                let points: Vec<Pt> = (0..count)
                    .map(|i| {
                        let a = (rotation - 90.0).to_radians() + std::f64::consts::TAU * i as f64 / count as f64;
                        let r = if star && i % 2 == 1 { radius * ratio.max(0.0) } else { *radius };
                        pt(*cx, *cy) + Pt::from_angle(a) * r
                    })
                    .collect();
                // A smooth indent uses the largest arc that fits between the points.
                round_corners(&points, |i| match (star && i % 2 == 1, *smooth_indents) {
                    (true, true) => f64::MAX,
                    (true, false) => 0.0,
                    _ => *corner_radius,
                })
                .into()
            }
            Shape::Line { x0, y0, x1, y1, width, arrow_start, arrow_end } => {
                let line = Path::from(Subpath::polygon([pt(*x0, *y0), pt(*x1, *y1)], false));
                let style = StrokeStyle { width: *width, cap: Cap::Butt, arrow_start: *arrow_start, arrow_end: *arrow_end, ..Default::default() };
                super::boolean::unite(&outline(&line, &style))?
            }
            Shape::Custom { name, x, y, w, h } => {
                let p = library::shape(name).ok_or_else(|| format!("The library has no shape `{name}`"))?;
                let b = p.bounds().ok_or("The shape is empty")?;
                let (sx, sy) = (w / b.w().max(1e-9), h / b.h().max(1e-9));
                p.transform(Matrix::translate(-b.x0, -b.y0).then(Matrix::scale(sx, sy)).then(Matrix::translate(*x, *y)))
            }
            Shape::Path { path } => path.clone(),
        };
        p.check()?;
        Ok(p)
    }

    /// Moves or scales the parameters when the shape stays the same type. `None`: the shape
    /// must become a path.
    pub fn transform(&self, m: Matrix) -> Option<Shape> {
        let mut s = self.clone();
        match &mut s {
            Shape::Path { path } => *path = path.transform(m),
            Shape::Line { x0, y0, x1, y1, width, .. } => {
                if !m.keeps_circles() {
                    return None;
                }
                let (a, b) = (m.apply(pt(*x0, *y0)), m.apply(pt(*x1, *y1)));
                (*x0, *y0, *x1, *y1) = (a.x, a.y, b.x, b.y);
                *width *= m.mean_scale();
            }
            Shape::Polygon { cx, cy, radius, rotation, corner_radius, .. } => {
                if !m.keeps_circles() || m.det() <= 0.0 {
                    return None;
                }
                let c = m.apply(pt(*cx, *cy));
                (*cx, *cy) = (c.x, c.y);
                *radius *= m.mean_scale();
                *corner_radius *= m.mean_scale();
                *rotation += m.b.atan2(m.a).to_degrees();
            }
            Shape::Rectangle { x, y, w, h, radii } => {
                let (sx, sy) = m.as_scale()?;
                if radii.iter().any(|&r| r > 0.0) && (sx - sy).abs() > 1e-9 * sx {
                    return None;
                }
                radii.iter_mut().for_each(|r| *r *= sx);
                (*x, *y, *w, *h) = (*x * sx + m.e, *y * sy + m.f, *w * sx, *h * sy);
            }
            Shape::Triangle { x, y, w, h, radius } => {
                let (sx, sy) = m.as_scale()?;
                if *radius > 0.0 && (sx - sy).abs() > 1e-9 * sx {
                    return None;
                }
                *radius *= sx;
                (*x, *y, *w, *h) = (*x * sx + m.e, *y * sy + m.f, *w * sx, *h * sy);
            }
            Shape::Ellipse { x, y, w, h } | Shape::Custom { x, y, w, h, .. } => {
                let (sx, sy) = m.as_scale()?;
                (*x, *y, *w, *h) = (*x * sx + m.e, *y * sy + m.f, *w * sx, *h * sy);
            }
        }
        Some(s)
    }
}

/// A rectangle. Radii that are too large for a side become smaller by the same factor.
pub fn rounded_rect(x: f64, y: f64, w: f64, h: f64, radii: [f64; 4]) -> Path {
    let mut r = radii.map(|r| if r.is_finite() { r.max(0.0) } else { 0.0 });
    let fit = [(r[0] + r[1], w), (r[1] + r[2], h), (r[2] + r[3], w), (r[3] + r[0], h)]
        .iter()
        .fold(1.0f64, |k, &(sum, side)| if sum > side { k.min(side / sum) } else { k });
    r = r.map(|r| r * fit);
    if r.iter().all(|&r| r == 0.0) {
        return Path::rect(x, y, w, h);
    }
    round_corners(&[pt(x, y), pt(x + w, y), pt(x + w, y + h), pt(x, y + h)], |i| r[i]).into()
}

/// A closed polygon with an arc at each corner. A radius that is too large for the sides
/// becomes the largest possible radius.
pub fn round_corners(points: &[Pt], radius: impl Fn(usize) -> f64) -> Subpath {
    let n = points.len();
    let mut curves: Vec<Cubic> = Vec::new();
    // The distance from each corner to the points where its arc starts and ends.
    let reach: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let (p, a, b) = (points[i], points[(i + n - 1) % n], points[(i + 1) % n]);
            let (Some(u), Some(v)) = ((a - p).unit(), (b - p).unit()) else { return (0.0, 0.0) };
            let half = u.cross(v).abs().atan2(u.dot(v)) * 0.5;
            let tan = half.tan();
            if !(tan > 1e-9 && tan < 1e9) {
                return (0.0, 0.0);
            }
            (radius(i).max(0.0) / tan, tan)
        })
        .collect();
    let trim = |i: usize| {
        let mut d = reach[i].0;
        for k in [(i + n - 1) % n, (i + 1) % n] {
            let side = points[i].dist(points[k]);
            let sum = reach[i].0 + reach[k].0;
            if sum > side {
                // Neighbour arcs share the side in proportion to their sizes.
                d = d.min(if reach[i].0.is_finite() && sum.is_finite() && reach[i].0 < 1e30 {
                    side * reach[i].0 / sum
                } else {
                    (side - reach[k].0.min(side * 0.5)).max(0.0)
                });
            }
        }
        d
    };
    for i in 0..n {
        let (p, a, b) = (points[i], points[(i + n - 1) % n], points[(i + 1) % n]);
        let d = trim(i);
        let (Some(u), Some(v)) = ((a - p).unit(), (b - p).unit()) else { continue };
        let (start, end) = (p + u * d, p + v * d);
        if let Some(last) = curves.last() {
            let from = last.p3;
            if from.dist(start) > 1e-9 {
                curves.push(Cubic::line(from, start));
            }
        }
        if d > 1e-9 {
            let r = d * reach[i].1;
            let center = p + (u + v).unit().unwrap_or_default() * r.hypot(d);
            let (s, e) = (start - center, end - center);
            let mut arc = arc_cubics(center, r, r, 0.0, s.angle(), s.cross(e).atan2(s.dot(e)));
            if let Some(c) = arc.first_mut() {
                c.p0 = start;
            }
            if let Some(c) = arc.last_mut() {
                c.p3 = end;
            }
            curves.extend(arc);
        } else if curves.is_empty() {
            // The first corner has no arc. A curve without a length keeps the point.
            curves.push(Cubic::line(p, p));
        }
    }
    let (Some(first), Some(last)) = (curves.first().copied(), curves.last().copied()) else { return Subpath::default() };
    if last.p3.dist(first.p0) > 1e-9 {
        curves.push(Cubic::line(last.p3, first.p0));
    }
    curves.retain(|c| c.extent() > 0.0);
    if curves.is_empty() {
        return Subpath::new(points.iter().map(|&p| Anchor::corner(p)).collect(), true);
    }
    Subpath::from_curves(&curves, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(p: &Path) -> f64 {
        p.subpaths.iter().map(Subpath::area).sum()
    }

    #[test]
    fn rectangles_have_separate_radii() {
        let s = Shape::Rectangle { x: 10.0, y: 20.0, w: 100.0, h: 60.0, radii: [0.0, 10.0, 20.0, 5.0] };
        let p = s.path().unwrap();
        let k = 1.0 - std::f64::consts::FRAC_PI_4;
        let expected = 6000.0 - k * (100.0 + 400.0 + 25.0);
        // One cubic for a quarter circle is up to 0.028 % outside of the circle. For these three
        // corners the area error is 0.12.
        assert!((area(&p) - expected).abs() < 0.15, "{} {expected}", area(&p));
        assert_eq!(p.anchor_count(), 7);
        assert_eq!(p.bounds().unwrap(), Path::rect(10.0, 20.0, 100.0, 60.0).bounds().unwrap());
        // Too large radii make a pill.
        let p = rounded_rect(0.0, 0.0, 100.0, 40.0, [99.0; 4]);
        assert!((area(&p) - (60.0 * 40.0 + std::f64::consts::PI * 400.0)).abs() < 0.5);
        assert_eq!(rounded_rect(0.0, 0.0, 10.0, 10.0, [f64::NAN; 4]).anchor_count(), 4);
    }

    #[test]
    fn polygons_and_stars() {
        let shape = |sides, ratio, corner_radius, smooth_indents| Shape::Polygon {
            cx: 50.0,
            cy: 50.0,
            radius: 40.0,
            sides,
            rotation: 0.0,
            ratio,
            corner_radius,
            smooth_indents,
        };
        let hexagon = shape(6, 1.0, 0.0, false).path().unwrap();
        assert_eq!(hexagon.anchor_count(), 6);
        assert!((area(&hexagon) - 1.5 * 3f64.sqrt() * 1600.0).abs() < 1e-6);
        assert!((hexagon.subpaths[0].anchors[0].p.dist(pt(50.0, 10.0))) < 1e-9);
        let star = shape(5, 0.5, 0.0, false).path().unwrap();
        assert_eq!(star.anchor_count(), 10);
        let soft = shape(5, 0.5, 6.0, false).path().unwrap();
        assert!(area(&soft) < area(&star) && soft.anchor_count() > 10);
        let indents = shape(5, 0.5, 0.0, true).path().unwrap();
        assert!(area(&indents) > area(&star), "a smooth indent fills the inner corner");
        // The sides limit the radius.
        let round = shape(4, 1.0, 1e9, false).path().unwrap();
        assert!((area(&round) - std::f64::consts::PI * 800.0).abs() < 3.0, "{}", area(&round));
    }

    #[test]
    fn parameters_follow_a_matrix() {
        let r = Shape::Rectangle { x: 1.0, y: 2.0, w: 10.0, h: 20.0, radii: [2.0; 4] };
        let m = Matrix::scale(3.0, 3.0).then(Matrix::translate(5.0, 6.0));
        let (a, b) = (r.transform(m).unwrap().path().unwrap(), r.path().unwrap().transform(m));
        for (x, y) in a.subpaths[0].anchors.iter().zip(&b.subpaths[0].anchors) {
            assert!(x.p.dist(y.p) < 1e-9);
        }
        assert!(r.transform(Matrix::rotate(10.0)).is_none() && r.transform(Matrix::scale(1.0, 2.0)).is_none());
        let s = Shape::Polygon { cx: 5.0, cy: 6.0, radius: 9.0, sides: 5, rotation: 12.0, ratio: 0.4, corner_radius: 1.0, smooth_indents: false };
        let m = Matrix::rotate(31.0).then(Matrix::scale(2.0, 2.0)).then(Matrix::translate(3.0, 4.0));
        let (a, b) = (s.transform(m).unwrap().path().unwrap(), s.path().unwrap().transform(m));
        assert!(a.subpaths[0].anchors.iter().zip(&b.subpaths[0].anchors).all(|(x, y)| x.p.dist(y.p) < 1e-9));
    }

    #[test]
    fn json_round_trip() {
        for s in [
            Shape::Ellipse { x: 1.0, y: 2.0, w: 3.0, h: 4.5 },
            Shape::Line { x0: 0.0, y0: 0.0, x1: 9.0, y1: 9.0, width: 2.0, arrow_start: 0.0, arrow_end: 4.0 },
            Shape::Path { path: Path::ellipse(pt(1.0, 2.0), 3.0, 4.0) },
        ] {
            let text = serde_json::to_string(&s).unwrap();
            assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), s);
        }
    }
}
