//! The filters of the menu Filter > Blur.

use serde_json::Value;

use super::super::registry::{Alias, FilterContext, FilterSpec, MapRequest, ParamSpec, Reach, Scope, Traits, Unit, Values};
use super::CoreFilter;
use super::conv::{Tap, box_blur, box_line, gaussian, gaussian_reach, taps, transpose};
use super::img::{Img, each_row, surface_rows};
use super::kernel::{Kernel, blur_scaled, ring};
use super::radial::{self, Quality};
use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;

/// The shapes of Shape Blur, in the order of `SHAPE_NAMES`.
const SHAPE_NAMES: &[&str] =
    &["circle", "ring", "square", "diamond", "triangle", "pentagon", "hexagon", "octagon", "star", "heart", "cross", "arrow"];

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.average",
            label: "Average",
            category: "Blur",
            description: "Fill the layer or the selection with its average color",
            params: &[],
            run: average,
        },
        traits: Traits { map: |_| MapRequest::Selection, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.blur",
            label: "Blur",
            category: "Blur",
            description: "Make hard edges a little softer",
            params: &[],
            run: |s, _, ctx| soften(s, ctx, 1),
        },
        traits: Traits { reach: |_| Reach::Pixels(1), spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.blurMore",
            label: "Blur More",
            category: "Blur",
            description: "Blur four times as strong as the Blur filter",
            params: &[],
            run: |s, _, ctx| soften(s, ctx, 4),
        },
        traits: Traits { reach: |_| Reach::Pixels(4), spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.boxBlur",
            label: "Box Blur…",
            category: "Blur",
            description: "Average the pixels in a square around each pixel",
            params: &[ParamSpec::float("radius", "Radius", Unit::Pixels, 1.0, 2000.0, 10.0)],
            run: |s, v, ctx| Ok(square(&Img::premul(s), v, ctx)?.surface()),
        },
        traits: Traits {
            reach: |v| Reach::Pixels(v.float("radius").ceil() as u32 + 1),
            spreads: true,
            run_deep: Some(|d, v, ctx| Ok(square(&Img::from_deep(d), v, ctx)?.deep())),
            ..Traits::DEFAULT
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.gaussianBlur",
            label: "Gaussian Blur…",
            category: "Blur",
            description: "Blur with a bell-shaped curve. The radius is the standard deviation",
            params: &[ParamSpec::float("radius", "Radius", Unit::Pixels, 0.0, 1000.0, 6.0)],
            run: gaussian_blur,
        },
        traits: Traits {
            reach: |v| Reach::Pixels(gaussian_reach(v.float("radius"))),
            spreads: true,
            run_deep: Some(gaussian_blur_deep),
            ..Traits::DEFAULT
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.motionBlur",
            label: "Motion Blur…",
            category: "Blur",
            description: "Blur in one direction, like a photo of a moving object",
            params: &[
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("distance", "Distance", Unit::Pixels, 1.0, 2000.0, 16.0),
            ],
            run: |s, v, ctx| Ok(motion(ctx, &Img::premul(s), v.float("angle"), v.float("distance"))?.surface()),
        },
        traits: Traits {
            reach: |v| Reach::Pixels((v.float("distance") * 0.5).ceil() as u32 + 1),
            spreads: true,
            run_deep: Some(|d, v, ctx| Ok(motion(ctx, &Img::from_deep(d), v.float("angle"), v.float("distance"))?.deep())),
            ..Traits::DEFAULT
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.radialBlur",
            label: "Radial Blur…",
            category: "Blur",
            description: "Blur in circles or along lines from a center point",
            params: &[
                ParamSpec::int("amount", "Amount", Unit::None, 1, 100, 8),
                ParamSpec::choice("method", "Blur Method", &["spin", "zoom"], 0),
                ParamSpec::choice("quality", "Quality", &["draft", "good", "best"], 1),
                ParamSpec::float("centerX", "Blur Center X", Unit::Percent, 0.0, 100.0, 50.0),
                ParamSpec::float("centerY", "Blur Center Y", Unit::Percent, 0.0, 100.0, 50.0),
            ],
            run: radial_blur,
        },
        traits: Traits { aliases: &[Alias::new("strength", "amount")], scope: Scope::SelectionBleed, spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.shapeBlur",
            label: "Shape Blur…",
            category: "Blur",
            description: "Blur with a shape as the kernel, for example a star or a heart",
            params: &[ParamSpec::float("radius", "Radius", Unit::Pixels, 5.0, 1000.0, 10.0), ParamSpec::choice("shape", "Shape", SHAPE_NAMES, 0)],
            run: shape_blur,
        },
        traits: Traits {
            lists: &["points"],
            reach: |v| Reach::Pixels((v.float("radius") * 1.5).ceil() as u32 + 2),
            spreads: true,
            ..Traits::DEFAULT
        },
    },
];

fn average(s: &Surface, _: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let n = s.w as usize * 4;
    let weight = |i: usize| match ctx.map {
        Some(m) => m.data.get(i).copied().unwrap_or(0) as u64,
        None => 255,
    };
    // Exact integer sums: weight times alpha times color.
    let mut sum = [0u128; 4];
    for (y, row) in s.data.chunks_exact(n).enumerate() {
        for (x, p) in row.chunks_exact(4).enumerate() {
            let k = weight(y * n + x * 4) * p[3] as u64;
            for c in 0..3 {
                sum[c] += (k * p[c] as u64) as u128;
            }
            sum[3] += k as u128;
        }
    }
    if sum[3] == 0 {
        return Err("There are no visible pixels to average".into());
    }
    let c: [u8; 3] = std::array::from_fn(|i| ((sum[i] + sum[3] / 2) / sum[3]) as u8);
    surface_rows(ctx, s.w as usize, s.h as usize, |y, row| {
        for (o, p) in row.chunks_exact_mut(4).zip(s.data[y * n..].chunks_exact(4)) {
            if p[3] > 0 {
                o.copy_from_slice(&[c[0], c[1], c[2], p[3]]);
            }
        }
    })
}

/// The kernel 0 1 0 / 1 4 1 / 0 1 0, `times` times in succession.
fn soften(s: &Surface, ctx: &FilterContext, times: usize) -> Result<Surface, String> {
    let r = times as i32;
    let size = 2 * times + 1;
    let mut k = vec![0.0f32; size * size];
    k[size * size / 2] = 1.0;
    for _ in 0..times {
        let old = k.clone();
        let at = |x: i32, y: i32| if x.abs() <= r && y.abs() <= r { old[((y + r) as usize) * size + (x + r) as usize] } else { 0.0 };
        for y in -r..=r {
            for x in -r..=r {
                let sum = 4.0 * at(x, y) + at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1);
                k[((y + r) as usize) * size + (x + r) as usize] = sum / 8.0;
            }
        }
    }
    let list: Vec<Tap> =
        (0..size * size).filter(|&i| k[i] > 0.0).map(|i| Tap { dx: (i % size) as i32 - r, dy: (i / size) as i32 - r, w: k[i] }).collect();
    Ok(taps(ctx, &Img::premul(s), &list)?.surface())
}

fn square(img: &Img, v: &Values, ctx: &FilterContext) -> Result<Img, String> {
    let r = v.float("radius");
    box_blur(ctx, img, r, r)
}

fn gaussian_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let r = v.float("radius");
    if r <= 0.0 { Ok(s.clone_surface()) } else { Ok(gaussian(ctx, &Img::premul(s), r)?.surface()) }
}

fn gaussian_blur_deep(d: &DeepBuffer, v: &Values, ctx: &FilterContext) -> Result<DeepBuffer, String> {
    let r = v.float("radius");
    if r <= 0.0 { Ok(d.clone()) } else { Ok(gaussian(ctx, &Img::from_deep(d), r)?.deep()) }
}

/// Up to this length a motion blur uses one or two pixels for each step of the line.
const DIRECT_MOTION: f32 = 200.0;

/// Averages the pixels on a line of `distance` pixels through each pixel. The angle is
/// counterclockwise from the horizontal direction. A distance of 1 changes nothing.
pub fn motion(ctx: &FilterContext, img: &Img, angle: f32, distance: f32) -> Result<Img, String> {
    let (sin, cos) = (angle as f64).to_radians().sin_cos();
    let (dx, dy) = (cos as f32, -sin as f32);
    let r = (distance * dx.abs().max(dy.abs()) - 1.0) * 0.5;
    if r <= 0.0 {
        return Ok(img.clone());
    }
    if dy.abs() < 1e-5 {
        return box_blur(ctx, img, r, 0.0);
    }
    if dx.abs() < 1e-5 {
        return box_blur(ctx, img, 0.0, r);
    }
    if distance <= DIRECT_MOTION {
        return taps(ctx, img, &line_taps(dx, dy, r));
    }
    if dx.abs() >= dy.abs() { long_motion(ctx, img, dy / dx, r) } else { Ok(transpose(&long_motion(ctx, &transpose(img), dx / dy, r)?)) }
}

/// The pixels of a line with their weights. The line goes `r` pixels to each side on its
/// longer axis.
fn line_taps(dx: f32, dy: f32, r: f32) -> Vec<Tap> {
    let flat = dx.abs() >= dy.abs();
    let slope = if flat { dy / dx } else { dx / dy };
    let whole = r.floor() as i32;
    let norm = 1.0 / (2.0 * r + 1.0);
    let mut out = Vec::new();
    for i in -whole - 1..=whole + 1 {
        let w = if i.abs() <= whole { 1.0 } else { r - whole as f32 } * norm;
        let v = i as f32 * slope;
        let (j, f) = (v.floor() as i32, v - v.floor());
        for (j, w) in [(j, w * (1.0 - f)), (j + 1, w * f)] {
            if w > 0.0 {
                out.push(if flat { Tap { dx: i, dy: j, w } } else { Tap { dx: j, dy: i, w } });
            }
        }
    }
    out
}

/// Motion blur with running sums along sloped lines, for a constant time at any distance.
/// `slope` is the step in y for one step in x, from -1 to 1.
fn long_motion(ctx: &FilterContext, img: &Img, slope: f32, r: f32) -> Result<Img, String> {
    /// The number of lines that are in memory at the same time.
    const BAND: usize = 128;
    let (w, h) = (img.w, img.h);
    let margin = r.ceil() as usize;
    // Line `c` has the points (x, c + slope * x).
    let span = slope * (w as f32 - 1.0);
    let first = 0f32.min(-span).floor() as i64 - 1;
    let last = (h as f32 - 1.0 + 0f32.max(-span)).ceil() as i64 + 1;
    let weights = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        [0.5 * (2.0 * t2 - t - t3), 0.5 * (2.0 - 5.0 * t2 + 3.0 * t3), 0.5 * (t + 4.0 * t2 - 3.0 * t3), 0.5 * (t3 - t2)]
    };
    let mut out = Img::new(w, h);
    let mut band = vec![[0.0f32; 4]; (BAND + 3) * w];
    let mut c0 = first;
    while c0 <= last {
        each_row(ctx, &mut band, w, |k, line| {
            let c = (c0 - 1 + k as i64) as f32;
            let points: Vec<[f32; 4]> = (0..w + 2 * margin)
                .map(|i| {
                    let x = i as f32 - margin as f32;
                    let y = c + slope * x;
                    let (j, k) = (y.floor() as isize, weights(y - y.floor()));
                    let col = i.saturating_sub(margin).min(w - 1);
                    let p = [img.row_clamped(j - 1)[col], img.row_clamped(j)[col], img.row_clamped(j + 1)[col], img.row_clamped(j + 2)[col]];
                    std::array::from_fn(|c| p[0][c] * k[0] + p[1][c] * k[1] + p[2][c] * k[2] + p[3][c] * k[3])
                })
                .collect();
            box_line(
                points.len(),
                4,
                r,
                |i| &points[i],
                |i, v| {
                    if let Some(o) = i.checked_sub(margin).and_then(|x| line.get_mut(x)) {
                        o.copy_from_slice(v);
                    }
                },
            );
        })?;
        each_row(ctx, &mut out.px, w, |y, row| {
            // The pixels of this row between line c0 and line c0 + BAND.
            let (a, b) = ((y as f32 - c0 as f32) / slope, (y as f32 - (c0 + BAND as i64) as f32) / slope);
            let lo = (a.min(b) - 2.0).max(0.0) as usize;
            let hi = ((a.max(b) + 3.0).max(0.0) as usize).min(w);
            for x in lo..hi {
                let c = y as f32 - slope * x as f32 - c0 as f32;
                if (0.0..BAND as f32).contains(&c) {
                    let i = c as usize;
                    let k = weights(c - i as f32);
                    let p = [band[i * w + x], band[(i + 1) * w + x], band[(i + 2) * w + x], band[(i + 3) * w + x]];
                    row[x] = std::array::from_fn(|c| p[0][c] * k[0] + p[1][c] * k[1] + p[2][c] * k[2] + p[3][c] * k[3]);
                }
            }
        })?;
        c0 += BAND as i64;
        ctx.report((c0 - first) as f32 / (last - first + 1) as f32);
    }
    Ok(out)
}

fn radial_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let img = Img::premul(s);
    let f = ctx.frame_for(img.w, img.h);
    let (cx, cy) = (f.w * v.float("centerX") / 100.0 - f.x, f.h * v.float("centerY") / 100.0 - f.y);
    let q = [Quality::Draft, Quality::Good, Quality::Best][v.choice("quality")];
    let amount = v.float("amount");
    let out = match v.choice("method") {
        0 => radial::spin(ctx, &img, cx, cy, amount.to_radians(), q)?,
        _ => radial::zoom(ctx, &img, cx, cy, amount / 100.0, q)?,
    };
    Ok(out.surface())
}

fn shape_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let name = SHAPE_NAMES[v.choice("shape")];
    let custom = v.list("points").map(polygon).transpose()?;
    let make = |r: f32| match &custom {
        Some(p) => Kernel::polygon(p, r),
        None => shape(name, r),
    };
    Ok(blur_scaled(ctx, &Img::premul(s), v.float("radius"), 40.0, make)?.surface())
}

/// Reads a list of points `[[x, y], ...]` with coordinates from -1 to 1.
fn polygon(v: &Value) -> Result<Vec<(f32, f32)>, String> {
    let err = || "`points` must be a list of 3 to 1000 points [x, y] with coordinates from -1 to 1".to_string();
    let list = v.as_array().filter(|a| (3..=1000).contains(&a.len())).ok_or_else(err)?;
    list.iter()
        .map(|p| {
            let c = |i: usize| p.get(i).and_then(Value::as_f64).filter(|n| (-1.0..=1.0).contains(n)).map(|n| n as f32);
            c(0).zip(c(1)).ok_or_else(err)
        })
        .collect()
}

fn shape(name: &str, radius: f32) -> Kernel {
    let points = match name {
        "ring" => {
            let mut p = ring(96, None);
            p.push(p[0]);
            // The inner circle in the opposite direction makes the hole.
            let inner: Vec<_> = p.iter().rev().map(|p| (p.0 * 0.6, p.1 * 0.6)).collect();
            p.extend(inner);
            p
        }
        "square" => vec![(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)],
        "diamond" => ring(4, None),
        "triangle" => ring(3, None),
        "pentagon" => ring(5, None),
        "hexagon" => ring(6, None),
        "octagon" => ring(8, None),
        "star" => ring(5, Some(0.4)),
        "heart" => (0..96)
            .map(|i| {
                let t = i as f32 / 96.0 * std::f32::consts::TAU;
                let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                (t.sin().powi(3), -(y + 2.5) / 16.0)
            })
            .collect(),
        "cross" => {
            const A: f32 = 0.33;
            vec![(-A, -1.0), (A, -1.0), (A, -A), (1.0, -A), (1.0, A), (A, A), (A, 1.0), (-A, 1.0), (-A, A), (-1.0, A), (-1.0, -A), (-A, -A)]
        }
        "arrow" => vec![(-1.0, -0.3), (0.1, -0.3), (0.1, -0.9), (1.0, 0.0), (0.1, 0.9), (0.1, 0.3), (-1.0, 0.3)],
        _ => ring(96, None),
    };
    Kernel::polygon(&points, radius)
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::super::conv::tests::{difference, noise};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::json;

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), &FilterContext::default()).unwrap()
    }

    #[test]
    fn the_average_ignores_transparent_pixels() {
        let mut s = Surface::new(4, 1, Rgba8::new(100, 0, 0, 255));
        s.set_pixel(1, 0, Rgba8::new(200, 0, 0, 255));
        s.set_pixel(2, 0, Rgba8::new(255, 255, 255, 0));
        s.set_pixel(3, 0, Rgba8::new(100, 0, 0, 0));
        let out = run("filter.blur.average", &s, json!({}));
        assert_eq!((out.get_pixel(0, 0), out.get_pixel(1, 0)), (Rgba8::new(150, 0, 0, 255), Rgba8::new(150, 0, 0, 255)));
        assert_eq!(out.get_pixel(2, 0).a, 0);
    }

    #[test]
    fn a_blur_adds_no_dark_edge_to_a_transparent_layer() {
        // An orange square with transparent black around it.
        let mut s = Surface::blank(60, 60);
        for y in 20..40 {
            for x in 20..40 {
                s.set_pixel(x, y, Rgba8::new(250, 120, 10, 255));
            }
        }
        for (id, p) in [
            ("filter.blur.gaussianBlur", json!({"radius": 4})),
            ("filter.blur.gaussianBlur", json!({"radius": 9})),
            ("filter.blur.boxBlur", json!({"radius": 5})),
            ("filter.blur.motionBlur", json!({"distance": 12, "angle": 30})),
            ("filter.blur.radialBlur", json!({"amount": 20})),
            ("filter.blur.shapeBlur", json!({"radius": 8, "shape": "star"})),
            ("filter.blur.blurMore", json!({})),
        ] {
            let out = run(id, &s, p);
            let mut soft = 0;
            for c in out.data.chunks_exact(4).filter(|c| c[3] >= 16) {
                assert!(c[0].abs_diff(250) <= 8 && c[1].abs_diff(120) <= 8 && c[2].abs_diff(10) <= 8, "{id}: {c:?}");
                soft += (c[3] < 250) as u32;
            }
            assert!(soft > 20, "{id} must make the edge soft");
        }
    }

    #[test]
    fn motion_blur_follows_the_angle_and_the_distance() {
        let mut dot = Img::new(61, 61);
        dot.px[30 * 61 + 30] = [1.0; 4];
        let ctx = FilterContext::default();
        let value = |a: f32, d: f32, x: usize, y: usize| motion(&ctx, &dot, a, d).unwrap().px[y * 61 + x][0];
        // Three pixels in the horizontal direction.
        for (x, v) in [(28, 0.0), (29, 1.0 / 3.0), (30, 1.0 / 3.0), (31, 1.0 / 3.0), (32, 0.0)] {
            assert!((value(0.0, 3.0, x, 30) - v).abs() < 1e-6);
            assert!((value(90.0, 3.0, 30, x) - v).abs() < 1e-6);
        }
        // Counterclockwise: 45 degrees goes up and to the right.
        assert!(value(45.0, 15.0, 33, 27) > 0.08 && value(45.0, 15.0, 33, 33) < 1e-6);
        assert!(value(135.0, 15.0, 27, 27) > 0.08);
        assert_eq!(difference(&motion(&ctx, &dot, 33.0, 1.0).unwrap(), &dot), 0.0);
    }

    #[test]
    fn long_motion_blur_agrees_with_the_direct_sum() {
        let ctx = FilterContext::default();
        // A smooth image: the two methods use different interpolation between the lines.
        let img = gaussian(&ctx, &noise::<4>(260, 170), 1.5).unwrap();
        for (dx, dy) in [(0.8f32, -0.6f32), (0.9, 0.2), (1.0, 1.0)] {
            let r = 70.3;
            let slow = taps(&ctx, &img, &line_taps(dx, dy, r)).unwrap();
            let d = difference(&long_motion(&ctx, &img, dy / dx, r).unwrap(), &slow);
            assert!(d < 0.004, "{dx} {dy}: {d}");
            let turned = transpose(&long_motion(&ctx, &transpose(&img), dy / dx, r).unwrap());
            let slow = taps(&ctx, &img, &line_taps(dy, dx, r)).unwrap();
            assert!(difference(&turned, &slow) < 0.004);
        }
    }

    #[test]
    fn a_radius_or_a_distance_of_zero_effect_changes_nothing() {
        let mut s = Surface::blank(9, 7);
        for (i, v) in s.data.iter_mut().enumerate() {
            *v = (i * 37 % 256) as u8 | 1;
        }
        assert_eq!(run("filter.blur.gaussianBlur", &s, json!({"radius": 0})).data, s.data);
        assert_eq!(run("filter.blur.motionBlur", &s, json!({"distance": 1, "angle": 20})).data, s.data);
    }

    #[test]
    fn shape_blur_reads_a_list_of_points_and_refuses_a_wrong_list() {
        let s = Surface::new(20, 20, Rgba8::white());
        assert_eq!(run("filter.blur.shapeBlur", &s, json!({"points": [[-1, -1], [1, -1], [0, 1]]})).data, s.data);
        let f = find("filter.blur.shapeBlur").unwrap();
        for bad in [json!([[0, 0]]), json!([[0, 0], [1, 2], [0, 1]]), json!([1, 2, 3])] {
            let v = f.values(&json!({"points": bad})).unwrap();
            assert!((f.run)(&s, &v, &FilterContext::default()).is_err(), "{bad}");
        }
    }
}
