//! Geometric selections: rectangle, ellipse, single row and column, and polygons.
//!
//! The value of an edge pixel is the exact part of the pixel area that is inside the shape.

use rayon::prelude::*;
use serde_json::Value;

use super::mask;
use crate::rt_core::raster::Mask8;
use crate::studio5::outline::{FillRule, fill_polygons};
use crate::studio5::params::Params;

/// Largest number of points in one polygon or path of a command.
pub const MAX_POINTS: usize = 200_000;

/// A box in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

pub const STYLES: &[&str] = &["normal", "fixedRatio", "fixedSize"];

impl Frame {
    /// Reads the box of the marquee tools.
    ///
    /// `x`, `y`, `w` and `h` give the box. A width or height of 0 means half of the canvas.
    /// With `fromCenter`, `x` and `y` are the center. The style "fixedRatio" gives the largest
    /// box with the ratio `ratioW : ratioH` in the box. The style "fixedSize" uses `ratioW` and
    /// `ratioH` as the size in pixels.
    pub fn from_params(p: &Params, doc_w: u32, doc_h: u32) -> Result<Frame, String> {
        let limit = 32768.0;
        let x = p.f32("x", 0.0, -limit..=limit)? as f64;
        let y = p.f32("y", 0.0, -limit..=limit)? as f64;
        // Callers of the base command got half of the canvas when they gave no size.
        let half = |v: f32, full: u32| if v == 0.0 { (full / 2).max(1) as f64 } else { v as f64 };
        let mut w = half(p.f32("w", 0.0, 0.0..=limit)?, doc_w);
        let mut h = half(p.f32("h", 0.0, 0.0..=limit)?, doc_h);
        let rw = p.f32("ratioW", 1.0, 0.001..=limit)? as f64;
        let rh = p.f32("ratioH", 1.0, 0.001..=limit)? as f64;
        match mask::choice(p, "style", STYLES, 0)? {
            1 => {
                let k = (w / rw).min(h / rh);
                (w, h) = (rw * k, rh * k);
            }
            2 => (w, h) = (rw, rh),
            _ => {}
        }
        Ok(if p.bool("fromCenter", false)? {
            Frame { x0: x - w / 2.0, y0: y - h / 2.0, x1: x + w / 2.0, y1: y + h / 2.0 }
        } else {
            Frame { x0: x, y0: y, x1: x + w, y1: y + h }
        })
    }
}

/// The covered part of each of `n` pixels on one axis, for the range from `a` to `b`.
fn spans(n: u32, a: f64, b: f64) -> Vec<f64> {
    (0..n).map(|i| (b.min(i as f64 + 1.0) - a.max(i as f64)).clamp(0.0, 1.0)).collect()
}

pub fn rectangle(w: u32, h: u32, f: Frame) -> Mask8 {
    let mut out = Mask8::new(w, h, 0);
    let (cx, cy) = (spans(out.w, f.x0, f.x1), spans(out.h, f.y0, f.y1));
    out.data.par_chunks_mut(out.w as usize).zip(&cy).for_each(|(row, &c)| {
        if c > 0.0 {
            for (v, &a) in row.iter_mut().zip(&cx) {
                *v = (a * c * 255.0 + 0.5) as u8;
            }
        }
    });
    out
}

/// The area of the unit circle at the origin inside the box `(x0, y0, x1, y1)`.
///
/// The box must be in the first quadrant (`0 <= x0 <= x1` and `0 <= y0 <= y1`).
fn quarter_circle_area(x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
    let half_chord = |v: f64| (1.0 - v * v).max(0.0).sqrt();
    // Between these two positions the circle is lower than the top edge of the box and
    // higher than the bottom edge.
    let top = half_chord(y1).clamp(x0, x1);
    let bottom = half_chord(y0).clamp(x0, x1);
    let under = |x: f64| {
        let x = x.min(1.0);
        (x * half_chord(x) + x.asin()) / 2.0
    };
    ((top - x0) * (y1 - y0) + under(bottom) - under(top) - (bottom - top) * y0).max(0.0)
}

/// The area of the unit circle at the origin inside a box in any position.
fn circle_area_in_box(x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
    let mut sum = 0.0;
    for (a, b) in [(x0.max(0.0), x1.max(0.0)), ((-x1).max(0.0), (-x0).max(0.0))] {
        for (c, d) in [(y0.max(0.0), y1.max(0.0)), ((-y1).max(0.0), (-y0).max(0.0))] {
            if b > a && d > c {
                sum += quarter_circle_area(a, c, b, d);
            }
        }
    }
    sum
}

/// The ellipse that touches the four sides of the box.
pub fn ellipse(w: u32, h: u32, f: Frame) -> Mask8 {
    let mut out = Mask8::new(w, h, 0);
    let (rx, ry) = ((f.x1 - f.x0) / 2.0, (f.y1 - f.y0) / 2.0);
    if !(rx > 0.0 && ry > 0.0) {
        return out;
    }
    let (cx, cy) = (f.x0 + rx, f.y0 + ry);
    let width = out.w as usize;
    out.data.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        // The pixel row in the space where the ellipse is the unit circle.
        let (v0, v1) = ((y as f64 - cy) / ry, (y as f64 + 1.0 - cy) / ry);
        let near = if v0 <= 0.0 && v1 >= 0.0 { 0.0 } else { v0.abs().min(v1.abs()) };
        if near >= 1.0 {
            return;
        }
        let far = v0.abs().max(v1.abs());
        let outer = rx * (1.0 - near * near).sqrt();
        let inner = if far < 1.0 { rx * (1.0 - far * far).sqrt() } else { -1.0 };
        let first = (cx - outer).floor().clamp(0.0, width as f64) as usize;
        let last = (cx + outer).ceil().clamp(0.0, width as f64) as usize;
        for (x, v) in row.iter_mut().enumerate().take(last).skip(first) {
            let (a, b) = (x as f64 - cx, x as f64 + 1.0 - cx);
            *v = if a.abs().max(b.abs()) <= inner {
                255
            } else {
                let part = circle_area_in_box(a / rx, v0, b / rx, v1) * rx * ry;
                (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
            };
        }
    });
    out
}

/// Fills polygons. The value of an edge pixel is the covered part of the pixel.
pub fn polygon(w: u32, h: u32, polygons: &[Vec<(f32, f32)>], rule: FillRule) -> Mask8 {
    fill_polygons(polygons, w, h, rule)
}

/// Reads a list of points: `[[x, y], …]` or `[{"x": x, "y": y}, …]`.
pub fn points(p: &Params, key: &str, min: usize) -> Result<Vec<(f32, f32)>, String> {
    let list = p.array(key)?.ok_or_else(|| format!("Missing `{key}`: a list of points such as [[10, 20], [30, 40]]"))?;
    parse_points(list, key, min)
}

pub fn parse_points(list: &[Value], key: &str, min: usize) -> Result<Vec<(f32, f32)>, String> {
    if list.len() < min {
        return Err(format!("`{key}` must have at least {min} points"));
    }
    if list.len() > MAX_POINTS {
        return Err(format!("`{key}` must have at most {MAX_POINTS} points"));
    }
    list.iter()
        .enumerate()
        .map(|(i, v)| point(v).ok_or_else(|| format!("`{key}`: point {i} must be [x, y] with numbers between -32768 and 32768")))
        .collect()
}

pub fn point(v: &Value) -> Option<(f32, f32)> {
    let (x, y) = match v.as_array() {
        Some(a) if a.len() >= 2 => (a[0].as_f64()?, a[1].as_f64()?),
        Some(_) => return None,
        None => (v.get("x")?.as_f64()?, v.get("y")?.as_f64()?),
    };
    let ok = |c: f64| c.is_finite() && c.abs() <= 32768.0;
    (ok(x) && ok(y)).then_some((x as f32, y as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::select::mask::stats;
    use serde_json::json;

    /// The covered part of a pixel from many samples.
    fn sampled(x: u32, y: u32, inside: impl Fn(f64, f64) -> bool) -> f64 {
        const N: u32 = 200;
        let mut n = 0u32;
        for j in 0..N {
            for i in 0..N {
                let (px, py) = (x as f64 + (i as f64 + 0.5) / N as f64, y as f64 + (j as f64 + 0.5) / N as f64);
                n += inside(px, py) as u32;
            }
        }
        n as f64 / (N * N) as f64
    }

    #[test]
    fn a_circle_has_the_exact_area_and_edges() {
        let f = Frame { x0: 10.3, y0: 7.7, x1: 90.3, y1: 87.7 };
        let m = ellipse(100, 100, f);
        let expected = std::f64::consts::PI * 40.0 * 40.0;
        assert!((stats(&m).area() - expected).abs() < 0.6, "{} and {expected}", stats(&m).area());
        let (cx, cy) = (50.3, 47.7);
        for (x, y) in [(10, 47), (22, 19), (50, 7), (78, 75), (89, 40), (30, 13)] {
            let part = sampled(x, y, |px, py| (px - cx).powi(2) + (py - cy).powi(2) <= 1600.0);
            assert!((m.get(x, y) as f64 / 255.0 - part).abs() < 0.006, "pixel {x},{y}: {} and {part}", m.get(x, y));
        }
    }

    #[test]
    fn an_ellipse_has_the_exact_area_and_is_cut_by_the_canvas() {
        let m = ellipse(200, 60, Frame { x0: 20.0, y0: 10.0, x1: 180.0, y1: 50.0 });
        let expected = std::f64::consts::PI * 80.0 * 20.0;
        assert!((stats(&m).area() - expected).abs() < 1.0);
        assert_eq!(stats(&m).bounds, Some((20, 10, 160, 40)));
        // The upper left quarter only.
        let q = ellipse(50, 50, Frame { x0: 0.0, y0: 0.0, x1: 100.0, y1: 100.0 });
        assert!((stats(&q).area() - std::f64::consts::PI * 625.0).abs() < 0.5);
        // An ellipse that is much smaller than one pixel.
        let tiny = ellipse(3, 3, Frame { x0: 1.25, y0: 1.25, x1: 1.75, y1: 1.75 });
        assert_eq!(tiny.get(1, 1), (std::f64::consts::PI * 0.0625 * 255.0 + 0.5) as u8);
    }

    #[test]
    fn a_rectangle_covers_the_exact_part_of_each_pixel() {
        let m = rectangle(6, 5, Frame { x0: 1.25, y0: 1.5, x1: 4.5, y1: 3.0 });
        assert_eq!((m.get(2, 2), m.get(1, 2), m.get(4, 2), m.get(2, 1)), (255, 191, 128, 128));
        assert_eq!(m.get(1, 1), 96);
        assert!((stats(&m).area() - 3.25 * 1.5).abs() < 0.02);
        assert_eq!(stats(&rectangle(4, 4, Frame { x0: -9.0, y0: -9.0, x1: -1.0, y1: 9.0 })).bounds, None);
        assert_eq!(stats(&rectangle(1, 1, Frame { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 })).selected, 1);
    }

    #[test]
    fn a_polygon_has_the_exact_area() {
        // A triangle with an area of 0.5 x 80 x 60.
        let m = polygon(100, 100, &[vec![(10.0, 10.0), (90.0, 10.0), (10.0, 70.0)]], FillRule::NonZero);
        assert!((stats(&m).area() - 2400.0).abs() < 1.0, "{}", stats(&m).area());
        // A regular hexagon: area = 1.5 x sqrt(3) x r².
        let hex: Vec<(f32, f32)> = (0..6)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_3 + 0.2;
                (50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin())
            })
            .collect();
        let area = stats(&polygon(100, 100, &[hex], FillRule::NonZero)).area();
        assert!((area - 1.5 * 3f64.sqrt() * 1600.0).abs() < 1.0, "{area}");
    }

    #[test]
    fn the_frame_follows_the_style_and_the_center() {
        let frame = |v: Value| Frame::from_params(&Params(&v), 200, 100);
        assert_eq!(frame(json!({})), Ok(Frame { x0: 0.0, y0: 0.0, x1: 100.0, y1: 50.0 }));
        assert_eq!(
            frame(json!({"x": 50, "y": 40, "w": 20, "h": 10, "fromCenter": true})),
            Ok(Frame { x0: 40.0, y0: 35.0, x1: 60.0, y1: 45.0 })
        );
        assert_eq!(
            frame(json!({"x": 10, "y": 10, "w": 90, "h": 40, "style": "fixedRatio", "ratioW": 3, "ratioH": 2})),
            Ok(Frame { x0: 10.0, y0: 10.0, x1: 70.0, y1: 50.0 })
        );
        assert_eq!(
            frame(json!({"x": 10, "y": 10, "style": "fixedSize", "ratioW": 64, "ratioH": 32})),
            Ok(Frame { x0: 10.0, y0: 10.0, x1: 74.0, y1: 42.0 })
        );
        assert!(frame(json!({"w": -5})).is_err());
        assert!(frame(json!({"w": "wide"})).is_err());
        assert!(frame(json!({"style": "round"})).is_err());
    }

    #[test]
    fn points_are_checked() {
        let read = |v: Value| points(&Params(&v), "points", 3);
        assert_eq!(read(json!({"points": [[1, 2], {"x": 3, "y": 4}, [5.5, 6]]})), Ok(vec![(1.0, 2.0), (3.0, 4.0), (5.5, 6.0)]));
        assert!(read(json!({})).is_err_and(|e| e.contains("points")));
        assert!(read(json!({"points": [[1, 2], [3, 4]]})).is_err());
        assert!(read(json!({"points": [[1, 2], [3], [5, 6]]})).is_err());
        assert!(read(json!({"points": [[1, 2], [3, 1e30], [5, 6]]})).is_err());
        assert!(read(json!({"points": "x"})).is_err());
    }
}
