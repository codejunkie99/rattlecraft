//! The filters of the menu Filter > Distort.
//!
//! Each filter gives the source position for an output position. With a selection, most of
//! them use the bounds of the selection as the complete image, as in Photoshop.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use serde_json::Value;

use super::super::registry::{Alias, FilterContext, FilterSpec, MapRequest, ParamSpec, Scope, Traits, Unit, Values};
use super::CoreFilter;
use super::img::{Edge, Img, warp};
use super::random::unit;
use crate::rt_core::raster::Surface;

const UNDEFINED: ParamSpec = ParamSpec::choice("undefinedAreas", "Undefined Areas", &["wrapAround", "repeatEdge"], 1);
/// The geometry of the filter uses the selection.
const AREA: Traits = Traits { scope: Scope::Selection, ..Traits::DEFAULT };

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.displace",
            label: "Displace…",
            category: "Distort",
            description: "Move pixels by the red and green values of another layer",
            params: &[
                ParamSpec::int("horizontalScale", "Horizontal Scale", Unit::Percent, -999, 999, 10),
                ParamSpec::int("verticalScale", "Vertical Scale", Unit::Percent, -999, 999, 10),
                ParamSpec::choice("displacementMap", "Displacement Map", &["stretchToFit", "tile"], 0),
                UNDEFINED,
                ParamSpec::int("mapLayer", "Map Layer Id (0 = Next Layer Below)", Unit::None, 0, i32::MAX, 0),
            ],
            run: displace,
        },
        traits: Traits { map: |v| MapRequest::Layer(v.int("mapLayer") as u32), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.pinch",
            label: "Pinch…",
            category: "Distort",
            description: "Squeeze the image toward the center, or push it out with a negative amount",
            params: &[ParamSpec::int("amount", "Amount", Unit::Percent, -100, 100, 60)],
            run: |s, v, ctx| {
                let a = v.float("amount") / 100.0;
                disk(s, ctx, Edge::Repeat, |r| r * (r * FRAC_PI_2).sin().max(1e-6).powf(-a), |_| 0.0)
            },
        },
        traits: AREA,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.polar",
            label: "Polar Coordinates…",
            category: "Distort",
            description: "Bend the image into a circle, or unroll a circle",
            params: &[ParamSpec::choice("mode", "Mode", &["rectangularToPolar", "polarToRectangular"], 0)],
            run: polar,
        },
        traits: AREA,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.ripple",
            label: "Ripple…",
            category: "Distort",
            description: "Move pixels in small waves, like ripples on water",
            params: &[
                ParamSpec::int("amount", "Amount", Unit::Percent, -999, 999, 100),
                ParamSpec::choice("size", "Size", &["small", "medium", "large"], 1),
            ],
            run: ripple,
        },
        traits: AREA,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.shear",
            label: "Shear…",
            category: "Distort",
            description: "Bend the image along a curve from top to bottom",
            params: &[
                ParamSpec::float("top", "Top", Unit::Percent, -100.0, 100.0, 0.0),
                ParamSpec::float("middle", "Middle", Unit::Percent, -100.0, 100.0, 20.0),
                ParamSpec::float("bottom", "Bottom", Unit::Percent, -100.0, 100.0, 0.0),
                ParamSpec::choice("undefinedAreas", "Undefined Areas", &["wrapAround", "repeatEdge"], 0),
            ],
            run: shear,
        },
        traits: Traits { lists: &["curve"], ..AREA },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.spherize",
            label: "Spherize…",
            category: "Distort",
            description: "Wrap the image around a sphere or a cylinder",
            params: &[
                ParamSpec::int("amount", "Amount", Unit::Percent, -100, 100, 60),
                ParamSpec::choice("mode", "Mode", &["normal", "horizontalOnly", "verticalOnly"], 0),
            ],
            run: spherize,
        },
        traits: AREA,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.twirl",
            label: "Twirl…",
            category: "Distort",
            description: "Turn the image more in the center than at the edge",
            params: &[ParamSpec::int("angle", "Angle", Unit::Degrees, -999, 999, 120)],
            run: |s, v, ctx| {
                let a = v.float("angle").to_radians();
                disk(s, ctx, Edge::Repeat, |r| r, |r| -a * (1.0 - r) * (1.0 - r))
            },
        },
        traits: AREA,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.wave",
            label: "Wave…",
            category: "Distort",
            description: "Move pixels with one or more wave generators",
            params: &[
                ParamSpec::int("generators", "Number of Generators", Unit::None, 1, 999, 1),
                ParamSpec::float("wavelengthMin", "Wavelength Min.", Unit::Pixels, 1.0, 999.0, 64.0),
                ParamSpec::float("wavelengthMax", "Wavelength Max.", Unit::Pixels, 1.0, 999.0, 64.0),
                ParamSpec::float("amplitudeMin", "Amplitude Min.", Unit::Pixels, 0.0, 999.0, 12.0),
                ParamSpec::float("amplitudeMax", "Amplitude Max.", Unit::Pixels, 0.0, 999.0, 12.0),
                ParamSpec::float("scaleX", "Horizontal Scale", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::float("scaleY", "Vertical Scale", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::choice("type", "Type", &["sine", "triangle", "square"], 0),
                UNDEFINED,
                ParamSpec::int("seed", "Randomize", Unit::None, 0, 999_999, 1),
            ],
            run: wave,
        },
        traits: Traits {
            aliases: &[
                Alias::new("wavelength", "wavelengthMin"),
                Alias::new("wavelength", "wavelengthMax"),
                Alias::new("amplitude", "amplitudeMin"),
                Alias::new("amplitude", "amplitudeMax"),
                Alias::new("amp", "amplitudeMin"),
                Alias::new("amp", "amplitudeMax"),
            ],
            ..AREA
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.zigZag",
            label: "ZigZag…",
            category: "Distort",
            description: "Make waves in circles around the center, like a stone in a pond",
            params: &[
                ParamSpec::int("amount", "Amount", Unit::Percent, -100, 100, 10),
                ParamSpec::int("ridges", "Ridges", Unit::None, 0, 20, 5),
                ParamSpec::choice("style", "Style", &["aroundCenter", "outFromCenter", "pondRipples"], 2),
            ],
            run: zigzag,
        },
        traits: AREA,
    },
];

/// The center and the half size of the area for the geometry, in image pixels.
#[derive(Clone, Copy)]
struct Oval {
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
}

fn oval(s: &Surface, ctx: &FilterContext) -> Oval {
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    Oval { cx: f.w * 0.5 - f.x, cy: f.h * 0.5 - f.y, rx: (f.w * 0.5).max(0.5), ry: (f.h * 0.5).max(0.5) }
}

fn edge(v: &Values) -> Edge {
    if v.choice("undefinedAreas") == 0 { Edge::Wrap } else { Edge::Repeat }
}

/// Moves the pixels in the largest ellipse of the area. `radius` gives the source distance
/// from the center for a distance from 0 to 1, and `turn` gives the angle in radians.
fn disk(s: &Surface, ctx: &FilterContext, e: Edge, radius: impl Fn(f32) -> f32 + Sync, turn: impl Fn(f32) -> f32 + Sync) -> Result<Surface, String> {
    let o = oval(s, ctx);
    warp(ctx, &Img::premul(s), e, |x, y| {
        let (u, v) = ((x - o.cx) / o.rx, (y - o.cy) / o.ry);
        let r = u.hypot(v);
        if r >= 1.0 || r == 0.0 {
            return (x, y);
        }
        let k = radius(r) / r;
        let (sin, cos) = turn(r).sin_cos();
        (o.cx + (u * cos - v * sin) * k * o.rx, o.cy + (u * sin + v * cos) * k * o.ry)
    })
}

fn polar(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let o = oval(s, ctx);
    let (left, top, w, h) = (o.cx - o.rx, o.cy - o.ry, 2.0 * o.rx, 2.0 * o.ry);
    let img = Img::premul(s);
    if v.choice("mode") == 0 {
        // The top row goes to the center. The left and the right edge meet at 12 o'clock.
        warp(ctx, &img, Edge::Repeat, |x, y| {
            let (u, v) = ((x - o.cx) / o.rx, (y - o.cy) / o.ry);
            let turn = (u.atan2(-v) / TAU).rem_euclid(1.0);
            (left + turn * w, top + u.hypot(v).min(1.0) * h)
        })
    } else {
        warp(ctx, &img, Edge::Repeat, |x, y| {
            let (sin, cos) = ((x - left) / w * TAU).sin_cos();
            let r = (y - top) / h;
            (o.cx + sin * r * o.rx, o.cy - cos * r * o.ry)
        })
    }
}

fn ripple(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    // The size sets the wavelength. The height of the waves grows with it.
    let length = [8.0, 18.0, 40.0][v.choice("size")] * v.scale();
    let a = v.float("amount") / 100.0 * length * 0.1;
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let k = TAU / length;
    warp(ctx, &Img::premul(s), Edge::Repeat, |x, y| {
        let (u, w) = ((x + f.x) * k, (y + f.y) * k);
        // A second, slower wave makes the pattern irregular.
        (x + a * (w.sin() + 0.4 * (w * 0.37 + u * 0.21).sin()), y + a * (u.sin() + 0.4 * (u * 0.41 - w * 0.17).sin()))
    })
}

/// Reads the list `curve`: points [position from 0 to 1, offset from -1 to 1].
fn curve(v: &Values) -> Result<Vec<(f32, f32)>, String> {
    let Some(list) = v.list("curve") else {
        return Ok(vec![(0.0, v.float("top") / 100.0), (0.5, v.float("middle") / 100.0), (1.0, v.float("bottom") / 100.0)]);
    };
    let err = || "`curve` must be a list of 2 to 100 points [position 0..1, offset -1..1] in rising order".to_string();
    let points: Vec<(f32, f32)> = list
        .as_array()
        .filter(|a| (2..=100).contains(&a.len()))
        .ok_or_else(err)?
        .iter()
        .map(|p| {
            let n = |i: usize| p.get(i).and_then(Value::as_f64).map(|n| n as f32);
            n(0).filter(|t| (0.0..=1.0).contains(t)).zip(n(1).filter(|t| (-1.0..=1.0).contains(t))).ok_or_else(err)
        })
        .collect::<Result<_, _>>()?;
    if points.windows(2).any(|p| p[1].0 <= p[0].0) { Err(err()) } else { Ok(points) }
}

/// A smooth curve through the points (Catmull-Rom with equal tangents at each point).
fn spline(p: &[(f32, f32)], t: f32) -> f32 {
    if t <= p[0].0 {
        return p[0].1;
    }
    let Some(i) = p.windows(2).position(|w| t < w[1].0) else { return p[p.len() - 1].1 };
    let slope = |i: usize| {
        let (a, b) = (p[i.saturating_sub(1)], p[(i + 1).min(p.len() - 1)]);
        (b.1 - a.1) / (b.0 - a.0)
    };
    let d = p[i + 1].0 - p[i].0;
    let u = (t - p[i].0) / d;
    let (u2, u3) = (u * u, u * u * u);
    p[i].1 * (2.0 * u3 - 3.0 * u2 + 1.0) + slope(i) * d * (u3 - 2.0 * u2 + u) + p[i + 1].1 * (3.0 * u2 - 2.0 * u3) + slope(i + 1) * d * (u3 - u2)
}

fn shear(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (points, o) = (curve(v)?, oval(s, ctx));
    warp(ctx, &Img::premul(s), edge(v), |x, y| (x - spline(&points, (y - o.cy + o.ry) / (2.0 * o.ry)) * o.rx, y))
}

fn spherize(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let a = v.float("amount") / 100.0;
    let bend = move |r: f32| {
        let target = if a >= 0.0 { r.min(1.0).asin() / FRAC_PI_2 } else { (r * FRAC_PI_2).sin() };
        r + (target - r) * a.abs()
    };
    let o = oval(s, ctx);
    let one = |p: f32, c: f32, size: f32| {
        let u = (p - c) / size;
        if u.abs() < 1.0 { c + bend(u.abs()) * u.signum() * size } else { p }
    };
    match v.choice("mode") {
        0 => disk(s, ctx, Edge::Repeat, bend, |_| 0.0),
        1 => warp(ctx, &Img::premul(s), Edge::Repeat, |x, y| (one(x, o.cx, o.rx), y)),
        _ => warp(ctx, &Img::premul(s), Edge::Repeat, |x, y| (x, one(y, o.cy, o.ry))),
    }
}

/// One period of a wave with values from -1 to 1. The square wave has short slopes, so that
/// its edges are smooth.
fn shape(kind: usize, t: f32) -> f32 {
    let t = t.rem_euclid(1.0);
    match kind {
        0 => (t * TAU).sin(),
        1 => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
        _ => {
            if t < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
    }
}

fn wave(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let range = |lo: &str, hi: &str| -> Result<(f32, f32), String> {
        let (a, b) = (v.float(lo), v.float(hi));
        if a > b { Err(format!("`{lo}` must not be larger than `{hi}`")) } else { Ok((a, b)) }
    };
    let (l0, l1) = range("wavelengthMin", "wavelengthMax")?;
    let (a0, a1) = range("amplitudeMin", "amplitudeMax")?;
    let n = v.int("generators");
    let (sx, sy, kind, seed) = (v.float("scaleX") / 100.0, v.float("scaleY") / 100.0, v.choice("type"), ctx.seed_for(v) as i32);
    // Each generator has a frequency, a height and a phase for each direction. A single
    // generator starts at phase 0.
    let list: Vec<[f32; 4]> = (0..n)
        .map(|i| {
            let r = |k: i32| unit(&[seed, i, k]);
            let phase = |k: i32| if n == 1 { 0.0 } else { r(k) };
            [1.0 / (l0 + (l1 - l0) * r(0)).max(0.1), (a0 + (a1 - a0) * r(1)) / n as f32, phase(2), phase(3)]
        })
        .collect();
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let (w, h) = (s.w as usize, s.h as usize);
    // The shift in x depends only on y, and the shift in y only on x. Tables with four values
    // for each pixel keep the time independent of the number of generators.
    const FINE: f32 = 4.0;
    let table = |len: usize, start: f32, phase: usize, k: f32| -> Vec<f32> {
        (0..(len + 3) * FINE as usize)
            .map(|i| {
                let p = i as f32 / FINE - 1.0 + start;
                list.iter().map(|g| g[1] * shape(kind, p * g[0] + g[phase])).sum::<f32>() * k
            })
            .collect()
    };
    let (dx, dy) = (table(h, f.y, 2, sx), table(w, f.x, 3, sy));
    let read = |t: &[f32], p: f32| {
        let u = ((p + 1.0) * FINE).clamp(0.0, (t.len() - 2) as f32);
        let i = u as usize;
        t[i] + (t[i + 1] - t[i]) * (u - i as f32)
    };
    warp(ctx, &Img::premul(s), edge(v), |x, y| (x + read(&dx, y), y + read(&dy, x)))
}

fn zigzag(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let a = v.float("amount") / 100.0;
    let ridges = v.float("ridges");
    let style = v.choice("style");
    // The waves are flat at the edge of the ellipse, so the image stays continuous.
    let wave = move |r: f32| (r * ridges * TAU).sin() * (1.0 - r);
    let out = move |r: f32| if style == 0 { r } else { (r + a * 0.25 * wave(r)).max(0.0) };
    let turn = move |r: f32| if style == 1 { 0.0 } else { a * PI * 0.5 * wave(r) * if style == 0 { 1.0 } else { 0.35 } };
    disk(s, ctx, Edge::Repeat, out, turn)
}

fn displace(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let map = ctx.map.unwrap_or(s);
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let (mw, mh) = (map.w as usize, map.h as usize);
    // A value of 0 or 255 moves a pixel by 128 pixels at a scale of 100 %.
    let k = |key: &str| v.float(key) / 100.0 * v.scale() * 255.0;
    let (kx, ky) = (k("horizontalScale"), k("verticalScale"));
    let tile = v.choice("displacementMap") == 1;
    let own = ctx.map.is_none();
    let field = Img::straight(map);
    let sampler = super::img::Sampler { img: &field, edge: if tile { Edge::Wrap } else { Edge::Repeat } };
    warp(ctx, &Img::premul(s), edge(v), |x, y| {
        let (px, py) = (x + f.x, y + f.y);
        let m = if own {
            sampler.bilinear(x, y)
        } else if tile {
            sampler.bilinear(px, py)
        } else {
            sampler.bilinear(px / f.w * mw as f32, py / f.h * mh as f32)
        };
        // Transparent parts of the map move nothing.
        let d = |c: usize| (m[c] - 128.0 / 255.0) * m[3];
        (x + d(0) * kx, y + d(1) * ky)
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::super::img::surface_from;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::json;

    fn run_map(id: &str, s: &Surface, p: Value, map: Option<&Surface>) -> Result<Surface, String> {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p)?, &FilterContext { map, ..Default::default() })
    }

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        run_map(id, s, p, None).unwrap()
    }

    /// The red channel has the x position and the green channel has the y position.
    fn grid(w: u32, h: u32) -> Surface {
        let data = (0..w * h).flat_map(|i| [(i % w) as u8, (i / w) as u8, 7, 255]).collect();
        surface_from(w as usize, h as usize, data)
    }

    #[test]
    fn neutral_values_change_nothing() {
        let s = grid(61, 40);
        for (id, p) in [
            ("filter.distort.twirl", json!({"angle": 0})),
            ("filter.distort.pinch", json!({"amount": 0})),
            ("filter.distort.spherize", json!({"amount": 0})),
            ("filter.distort.ripple", json!({"amount": 0})),
            ("filter.distort.shear", json!({"middle": 0})),
            ("filter.distort.wave", json!({"amplitudeMin": 0, "amplitudeMax": 0})),
            ("filter.distort.zigZag", json!({"amount": 0})),
            ("filter.distort.displace", json!({"horizontalScale": 0, "verticalScale": 0})),
        ] {
            assert!(run(id, &s, p).data.iter().zip(&s.data).all(|(a, b)| a.abs_diff(*b) <= 1), "{id}");
        }
    }

    #[test]
    fn a_twirl_turns_the_center_and_keeps_the_corners() {
        let s = grid(201, 201);
        let out = run("filter.distort.twirl", &s, json!({"angle": 90}));
        // Near the center the image turns 90 degrees clockwise: the pixel right of the center
        // shows the pixel above it.
        let p = out.get_pixel(110, 100);
        assert!((p.r as i32 - 101).abs() <= 3 && (p.g as i32 - 90).abs() <= 2, "{p:?}");
        assert_eq!(out.get_pixel(3, 3), s.get_pixel(3, 3));
    }

    #[test]
    fn pinch_and_spherize_move_content_in_opposite_directions() {
        let s = grid(201, 201);
        let at = |id: &str, a: i32| run(id, &s, json!({"amount": a})).get_pixel(150, 100).r as i32;
        assert!(at("filter.distort.pinch", 60) > 153 && at("filter.distort.pinch", -60) < 147);
        // At half of the radius a complete sphere shows asin(0.5) / 90 degrees = 1/3.
        assert!((at("filter.distort.spherize", 100) - 133).abs() <= 1);
        let h = run("filter.distort.spherize", &s, json!({"amount": 100, "mode": "horizontalOnly"}));
        assert!((h.get_pixel(150, 30).r as i32 - 133).abs() <= 1 && h.get_pixel(150, 30).g == 30);
    }

    #[test]
    fn polar_coordinates_have_an_inverse() {
        let s = grid(200, 200);
        let bent = run("filter.distort.polar", &s, json!({}));
        // The top row is in the center, and 3 o'clock is a quarter of the width.
        assert!(bent.get_pixel(100, 100).g <= 2);
        let p = bent.get_pixel(150, 100);
        assert!((p.r as i32 - 50).abs() <= 1 && (p.g as i32 - 101).abs() <= 1, "{p:?}");
        let back = run("filter.distort.polar", &bent, json!({"mode": "polarToRectangular"}));
        for (x, y) in [(40, 60), (150, 120), (90, 180)] {
            let p = back.get_pixel(x, y);
            assert!((p.r as i32 - x as i32).abs() <= 2 && (p.g as i32 - y as i32).abs() <= 2, "{p:?}");
        }
    }

    #[test]
    fn a_wave_and_a_shear_follow_their_formula() {
        let s = grid(200, 100);
        let out = run("filter.distort.wave", &s, json!({"wavelength": 40, "amplitude": 10, "scaleY": 0}));
        // A quarter of the wavelength below the origin is the peak: the source is 10 pixels right.
        assert!((out.get_pixel(100, 10).r as i32 - 110).abs() <= 1);
        assert!((out.get_pixel(100, 30).r as i32 - 90).abs() <= 1);
        let out = run("filter.distort.shear", &s, json!({"curve": [[0, -0.2], [1, 0.2]], "undefinedAreas": "repeatEdge"}));
        assert!((out.get_pixel(100, 0).r as i32 - 120).abs() <= 1 && (out.get_pixel(100, 99).r as i32 - 80).abs() <= 1);
        assert!(run_map("filter.distort.shear", &s, json!({"curve": [[0, 0]]}), None).is_err());
        assert!(run_map("filter.distort.wave", &s, json!({"wavelengthMin": 90, "wavelengthMax": 10}), None).is_err());
    }

    #[test]
    fn displace_reads_the_map() {
        let s = grid(100, 60);
        let map = Surface::new(3, 3, Rgba8::new(255, 128, 0, 255));
        let out = run_map("filter.distort.displace", &s, json!({"horizontalScale": 10}), Some(&map)).unwrap();
        // (255 - 128) * 10 % = 12.7 pixels.
        let p = out.get_pixel(50, 30);
        assert!((p.r as i32 - 63).abs() <= 1 && p.g == 30, "{p:?}");
        let clear = Surface::blank(3, 3);
        assert_eq!(run_map("filter.distort.displace", &s, json!({}), Some(&clear)).unwrap().data, s.data);
    }
}
