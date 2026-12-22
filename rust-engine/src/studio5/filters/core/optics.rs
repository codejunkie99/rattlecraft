//! Lens Blur and the filters of the menu Filter > Blur Gallery: the blur changes from place to
//! place.

use rayon::prelude::*;

use super::super::registry::{FilterContext, FilterSpec, MapRequest, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::img::{Buf, Edge, Img, Plane, Sampler, each_row, lerp, luma, smoothstep, store, surface_rows, unpremul};
use super::kernel::{Kernel, blur_scaled};
use super::radial::{Quality, spin};
use super::random::Row;
use crate::rt_core::raster::Surface;

/// The parameters of a Blur Gallery filter and the common ones for bright points and grain.
macro_rules! gallery {
    ($($own:expr),* $(,)?) => {
        &[
            $($own,)*
            ParamSpec::float("lightBokeh", "Light Bokeh", Unit::Percent, 0.0, 100.0, 0.0),
            ParamSpec::float("bokehColor", "Bokeh Color", Unit::Percent, 0.0, 100.0, 100.0),
            ParamSpec::int("lightRangeLow", "Light Range Black", Unit::None, 0, 255, 191),
            ParamSpec::int("lightRangeHigh", "Light Range White", Unit::None, 0, 255, 255),
            ParamSpec::float("noise", "Noise Amount", Unit::Percent, 0.0, 100.0, 0.0),
            ParamSpec::int("seed", "Seed", Unit::None, 0, 999_999, 1),
        ]
    };
}

const CENTER_X: ParamSpec = ParamSpec::float("centerX", "Center X", Unit::Percent, -100.0, 200.0, 50.0);
const CENTER_Y: ParamSpec = ParamSpec::float("centerY", "Center Y", Unit::Percent, -100.0, 200.0, 50.0);
const RADIUS_X: ParamSpec = ParamSpec::float("radiusX", "Ellipse Width", Unit::Percent, 1.0, 400.0, 35.0);
const RADIUS_Y: ParamSpec = ParamSpec::float("radiusY", "Ellipse Height", Unit::Percent, 1.0, 400.0, 35.0);
const ROTATION: ParamSpec = ParamSpec::float("rotation", "Rotation", Unit::Degrees, -360.0, 360.0, 0.0);
const BLUR: ParamSpec = ParamSpec::float("radius", "Blur", Unit::Pixels, 0.0, 500.0, 15.0);

fn blur_reach(v: &Values) -> Reach {
    Reach::Pixels(v.float("radius").ceil() as u32 + 3)
}

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.lensBlur",
            label: "Lens Blur…",
            category: "Blur",
            description: "Blur like a camera lens, with the shape of the iris and an optional depth map",
            params: &[
                ParamSpec::choice("source", "Depth Map", &["none", "transparency", "layerMask", "alphaChannel"], 0),
                ParamSpec::int("alphaChannel", "Alpha Channel", Unit::None, 0, 99, 0),
                ParamSpec::int("focalDistance", "Blur Focal Distance", Unit::None, 0, 255, 0),
                ParamSpec::bool("invert", "Invert", false),
                ParamSpec::choice("shape", "Iris Shape", &["triangle", "square", "pentagon", "hexagon", "heptagon", "octagon"], 3),
                ParamSpec::float("radius", "Radius", Unit::Pixels, 0.0, 100.0, 15.0),
                ParamSpec::float("bladeCurvature", "Blade Curvature", Unit::None, 0.0, 100.0, 0.0),
                ParamSpec::float("rotation", "Rotation", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("brightness", "Highlight Brightness", Unit::None, 0.0, 100.0, 0.0),
                ParamSpec::int("threshold", "Highlight Threshold", Unit::None, 0, 255, 255),
                ParamSpec::float("noise", "Noise Amount", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::choice("distribution", "Noise Distribution", &["uniform", "gaussian"], 0),
                ParamSpec::bool("monochromatic", "Monochromatic", false),
                ParamSpec::int("seed", "Seed", Unit::None, 0, 999_999, 1),
            ],
            run: lens_blur,
        },
        traits: Traits {
            reach: blur_reach,
            spreads: true,
            map: |v| match v.choice("source") {
                1 => MapRequest::Transparency,
                2 => MapRequest::LayerMask,
                3 => MapRequest::AlphaChannel(v.int("alphaChannel") as u32),
                _ => MapRequest::None,
            },
            ..Traits::DEFAULT
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.fieldBlur",
            label: "Field Blur…",
            category: "Blur Gallery",
            description: "Blur with a different strength at each pin",
            params: gallery![BLUR],
            run: field_blur,
        },
        traits: Traits { lists: &["pins"], spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.irisBlur",
            label: "Iris Blur…",
            category: "Blur Gallery",
            description: "Keep an ellipse sharp and blur the area around it",
            params: gallery![
                BLUR,
                CENTER_X,
                CENTER_Y,
                RADIUS_X,
                RADIUS_Y,
                ROTATION,
                ParamSpec::float("roundness", "Roundness", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::float("sharpArea", "Sharp Area", Unit::Percent, 0.0, 100.0, 50.0),
            ],
            run: |s, v, ctx| {
                let e = Ellipse::new(s, v, ctx, v.float("roundness"));
                let inner = v.float("sharpArea") / 100.0;
                gallery_blur(s, v, ctx, v.float("radius"), |x, y| smoothstep(inner, inner.max(0.99) + 0.01, e.size(x, y)))
            },
        },
        traits: Traits { reach: blur_reach, spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.tiltShift",
            label: "Tilt-Shift…",
            category: "Blur Gallery",
            description: "Keep a band sharp and blur both sides, like a photo of a small model",
            params: gallery![
                CENTER_X,
                ParamSpec::float("focus", "Focus Position", Unit::Percent, -100.0, 200.0, 55.0),
                ParamSpec::float("band", "Sharp Band", Unit::Percent, 0.0, 400.0, 24.0),
                ParamSpec::float("transition", "Transition", Unit::Percent, 0.0, 400.0, 22.0),
                ParamSpec::float("radius", "Blur", Unit::Pixels, 0.0, 500.0, 6.0),
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
            ],
            run: |s, v, ctx| {
                let f = ctx.frame_for(s.w as usize, s.h as usize);
                let (sin, cos) = v.float("angle").to_radians().sin_cos();
                let (cx, cy) = (f.w * v.float("centerX") / 100.0 - f.x, f.h * v.float("focus") / 100.0 - f.y);
                let half = f.h * v.float("band") / 200.0;
                let soft = (f.h * v.float("transition") / 100.0).max(1.0);
                gallery_blur(s, v, ctx, v.float("radius"), |x, y| {
                    let d = ((x - cx) * sin + (y - cy) * cos).abs();
                    smoothstep(half, half + soft, d)
                })
            },
        },
        traits: Traits { reach: blur_reach, spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.pathBlur",
            label: "Path Blur…",
            category: "Blur Gallery",
            description: "Blur along a path",
            params: &[
                ParamSpec::float("speed", "Speed", Unit::Pixels, 0.0, 500.0, 50.0),
                ParamSpec::float("taper", "Taper", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::bool("centered", "Centered Blur", true),
            ],
            run: path_blur,
        },
        traits: Traits { lists: &["path"], reach: |v| Reach::Pixels(v.float("speed").ceil() as u32 + 2), spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.spinBlur",
            label: "Spin Blur…",
            category: "Blur Gallery",
            description: "Turn an ellipse around its center, like a wheel",
            params: &[
                ParamSpec::float("angle", "Blur Angle", Unit::Degrees, 0.0, 360.0, 15.0),
                CENTER_X,
                CENTER_Y,
                RADIUS_X,
                RADIUS_Y,
                ROTATION,
                ParamSpec::float("fullArea", "Full Blur Area", Unit::Percent, 0.0, 100.0, 70.0),
            ],
            run: spin_blur,
        },
        traits: Traits::DEFAULT,
    },
];

/// An ellipse in the pixels of the image.
struct Ellipse {
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    sin: f32,
    cos: f32,
    power: f32,
}

impl Ellipse {
    fn new(s: &Surface, v: &Values, ctx: &FilterContext, roundness: f32) -> Self {
        let f = ctx.frame_for(s.w as usize, s.h as usize);
        let (sin, cos) = v.float("rotation").to_radians().sin_cos();
        Self {
            cx: f.w * v.float("centerX") / 100.0 - f.x,
            cy: f.h * v.float("centerY") / 100.0 - f.y,
            rx: (f.w * v.float("radiusX") / 100.0).max(0.5),
            ry: (f.h * v.float("radiusY") / 100.0).max(0.5),
            sin,
            cos,
            power: 2.0 + roundness / 100.0 * 6.0,
        }
    }

    /// 0 at the center, 1 on the ellipse, and more outside. The rotation is counterclockwise.
    #[inline(always)]
    fn size(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let u = ((dx * self.cos - dy * self.sin) / self.rx).abs();
        let v = ((dx * self.sin + dy * self.cos) / self.ry).abs();
        if self.power <= 2.0 { u.hypot(v) } else { (u.powf(self.power) + v.powf(self.power)).powf(1.0 / self.power) }
    }
}

/// The opening of an iris. `curvature` bends the blades from straight lines (0) to a circle (1).
fn iris(blades: usize, curvature: f32, rotation: f32) -> Vec<(f32, f32)> {
    // Each number of blades from 3 to 8 divides 840, so all corners are points of the shape.
    const POINTS: usize = 840;
    let half = std::f32::consts::PI / blades as f32;
    let turn = rotation.to_radians();
    (0..POINTS)
        .map(|i| {
            let step = i % (POINTS / blades);
            let a = step as f32 / POINTS as f32 * std::f32::consts::TAU;
            let side = half.cos() / (a - half).cos();
            let r = side + (1.0 - side) * curvature;
            let t = i as f32 / POINTS as f32 * std::f32::consts::TAU + turn;
            (t.sin() * r, -t.cos() * r)
        })
        .collect()
}

/// Makes bright pixels brighter than white, so that the shape of the iris stays visible after
/// the blur. `color` 0 makes these points gray, and 1 keeps their color.
fn highlights(img: &Img, gain: f32, low: f32, high: f32, color: f32) -> Img {
    if gain <= 0.0 {
        return img.clone();
    }
    img.map(|p| {
        if p[3] <= 0.0 {
            return p;
        }
        let l = luma(p[0], p[1], p[2]);
        let t = smoothstep(low, high.max(low + 0.004), l / p[3]);
        let k = 1.0 + gain * t;
        let c = |v: f32| (v + (l - v) * (1.0 - color) * t) * k;
        [c(p[0]), c(p[1]), c(p[2]), p[3]]
    })
}

/// The parts of the largest radius that [`variable`] calculates.
const STEPS: [f32; 5] = [0.0, 0.15, 0.35, 0.65, 1.0];

/// How much the result with the radius `STEPS[i]` counts for a pixel that needs `part`.
#[inline(always)]
fn share(part: f32, i: usize) -> f32 {
    let v = STEPS[i];
    if i > 0 && part < v {
        ((part - STEPS[i - 1]) / (v - STEPS[i - 1])).max(0.0)
    } else if i + 1 < STEPS.len() && part > v {
        ((STEPS[i + 1] - part) / (STEPS[i + 1] - v)).max(0.0)
    } else {
        1.0
    }
}

/// Blurs each pixel with its own part of `radius`: 0 is sharp, 1 is the complete radius.
/// `bright` is the image with stronger highlights. The function calculates some fixed radii
/// and mixes the two nearest ones, so only one of them is in memory at a time.
fn variable(ctx: &FilterContext, img: &Img, bright: &Img, radius: f32, shape: &[(f32, f32)], part: &Plane) -> Result<Img, String> {
    let mut out = Img::from_rows(ctx, img.w, img.h, |y, row| {
        for ((o, p), k) in row.iter_mut().zip(img.row(y)).zip(part.row(y)) {
            let k = share(k[0], 0);
            *o = p.map(|v| v * k);
        }
    })?;
    for i in 1..STEPS.len() {
        if !part.px.par_iter().any(|p| share(p[0], i) > 0.0) {
            continue;
        }
        let level = blur_scaled(ctx, bright, radius * STEPS[i], 24.0, |r| Kernel::polygon(shape, r))?;
        each_row(ctx, &mut out.px, img.w, |y, row| {
            for ((o, p), k) in row.iter_mut().zip(level.row(y)).zip(part.row(y)) {
                let k = share(k[0], i);
                if k > 0.0 {
                    for c in 0..4 {
                        o[c] += p[c] * k;
                    }
                }
            }
        })?;
        ctx.report(i as f32 / STEPS.len() as f32);
    }
    Ok(out)
}

/// Grain for the blurred areas, because a blur removes the grain of the photo.
struct Grain {
    amount: f32,
    gaussian: bool,
    mono: bool,
    seed: u32,
}

fn finish(ctx: &FilterContext, img: &Img, part: &Plane, g: &Grain) -> Result<Surface, String> {
    if g.amount <= 0.0 {
        return Ok(img.surface());
    }
    let f = ctx.frame_for(img.w, img.h);
    let (fx, fy) = (f.x.round() as i32, f.y.round() as i32);
    surface_rows(ctx, img.w, img.h, |y, row| {
        let rows: [Row; 3] = std::array::from_fn(|c| Row::new(g.seed, y as i32 + fy, if g.mono { 0 } else { c as i32 }));
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let p = img.px[y * img.w + x];
            let k = g.amount * part.px[y * img.w + x][0];
            let c = unpremul(p);
            let c: [f32; 3] = std::array::from_fn(|i| {
                let n = if g.gaussian { rows[i].normal(x as i32 + fx) * 0.5 } else { rows[i].signed(x as i32 + fx) };
                (c[i].min(1.0) + n * k).clamp(0.0, 1.0)
            });
            store([c[0] * p[3], c[1] * p[3], c[2] * p[3], p[3]], o);
        }
    })
}

fn lens_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let radius = v.float("radius");
    let img = Img::premul(s);
    let (w, h) = (img.w, img.h);
    let focus = v.float("focalDistance");
    let flip = v.bool("invert");
    let map = if v.choice("source") == 0 { None } else { ctx.map.filter(|m| m.w == s.w && m.h == s.h) };
    let part = Plane::from_rows(ctx, w, h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = [map.map_or(1.0, |m| {
                let d = m.data[(y * w + x) * 4];
                let d = if flip { 255 - d } else { d };
                (d as f32 - focus).abs() / 255.0
            })];
        }
    })?;
    if radius <= 0.0 && v.float("noise") <= 0.0 {
        return Ok(s.clone_surface());
    }
    let low = v.float("threshold") / 255.0;
    let bright = highlights(&img, v.float("brightness") / 100.0 * 12.0, low - 0.02, low, 1.0);
    let shape = iris(v.choice("shape") + 3, v.float("bladeCurvature") / 100.0, v.float("rotation"));
    let out = variable(ctx, &img, &bright, radius, &shape, &part)?;
    let grain =
        Grain { amount: v.float("noise") / 100.0, gaussian: v.choice("distribution") == 1, mono: v.bool("monochromatic"), seed: ctx.seed_for(v) };
    finish(ctx, &out, &part, &grain)
}

/// The common part of the Blur Gallery. `amount(x, y)` gives the part of `radius` at a place.
fn gallery_blur(s: &Surface, v: &Values, ctx: &FilterContext, radius: f32, amount: impl Fn(f32, f32) -> f32 + Sync) -> Result<Surface, String> {
    if radius <= 0.0 {
        return Ok(s.clone_surface());
    }
    let img = Img::premul(s);
    let part = Plane::from_rows(ctx, img.w, img.h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = [amount(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0)];
        }
    })?;
    let (low, high) = (v.float("lightRangeLow") / 255.0, v.float("lightRangeHigh") / 255.0);
    let bright = highlights(&img, v.float("lightBokeh") / 100.0 * 12.0, low, high, v.float("bokehColor") / 100.0);
    let out = variable(ctx, &img, &bright, radius, &iris(8, 1.0, 0.0), &part)?;
    finish(ctx, &out, &part, &Grain { amount: v.float("noise") / 100.0, gaussian: true, mono: true, seed: ctx.seed_for(v) })
}

/// Reads a number from an object of a list.
fn number(o: &serde_json::Value, key: &str, min: f64, max: f64) -> Result<f32, String> {
    let n = o.get(key).and_then(|n| n.as_f64()).filter(|n| (min..=max).contains(n));
    n.map(|n| n as f32).ok_or_else(|| format!("Each pin needs the number \"{key}\" from {min} to {max}"))
}

fn field_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let mut pins: Vec<(f32, f32, f32)> = Vec::new();
    if let Some(list) = v.list("pins") {
        let list = list.as_array().filter(|l| (1..=64).contains(&l.len())).ok_or("\"pins\" must be a list with 1 to 64 pins")?;
        for p in list {
            let (x, y) = (number(p, "x", -100.0, 200.0)?, number(p, "y", -100.0, 200.0)?);
            pins.push((f.w * x / 100.0 - f.x, f.h * y / 100.0 - f.y, number(p, "blur", 0.0, 500.0)? * v.scale()));
        }
    }
    if pins.is_empty() {
        return gallery_blur(s, v, ctx, v.float("radius"), |_, _| 1.0);
    }
    let most = pins.iter().fold(0.0f32, |m, p| m.max(p.2));
    gallery_blur(s, v, ctx, most, |x, y| {
        // Each pin counts with the inverse of the square of its distance.
        let (mut sum, mut n) = (0.0f32, 0.0f32);
        for (px, py, r) in &pins {
            let k = 1.0 / ((x - px) * (x - px) + (y - py) * (y - py) + 0.01);
            sum += k * r;
            n += k;
        }
        sum / n / most
    })
}

fn spin_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let angle = v.float("angle");
    if angle <= 0.0 {
        return Ok(s.clone_surface());
    }
    let img = Img::premul(s);
    let e = Ellipse::new(s, v, ctx, 0.0);
    let turned = spin(ctx, &img, e.cx, e.cy, angle.to_radians(), Quality::Good)?;
    let inner = v.float("fullArea") / 100.0;
    let w = img.w;
    surface_rows(ctx, w, img.h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let i = y * w + x;
            let t = 1.0 - smoothstep(inner, inner.max(0.99) + 0.01, e.size(x as f32 + 0.5, y as f32 + 0.5));
            if t <= 0.0 {
                o.copy_from_slice(&s.data[i * 4..i * 4 + 4]);
            } else {
                store(lerp(img.px[i], turned.px[i], t), o);
            }
        }
    })
}

fn path_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let speed = v.float("speed");
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let mut points: Vec<(f32, f32)> = vec![(25.0, 50.0), (75.0, 50.0)];
    if let Some(list) = v.list("path") {
        let bad = || "\"path\" must be a list of 2 to 256 points [x, y] in percent".to_string();
        let list = list.as_array().filter(|l| (2..=256).contains(&l.len())).ok_or_else(bad)?;
        points.clear();
        for p in list {
            let get = |i: usize| p.get(i).and_then(|n| n.as_f64()).filter(|n| (-100.0..=200.0).contains(n)).map(|n| n as f32);
            points.push(get(0).zip(get(1)).ok_or_else(bad)?);
        }
    }
    if speed <= 0.5 {
        return Ok(s.clone_surface());
    }
    let points: Vec<(f32, f32)> = points.iter().map(|(x, y)| (f.w * x / 100.0 - f.x, f.h * y / 100.0 - f.y)).collect();
    let lines: Vec<((f32, f32), (f32, f32))> = points.windows(2).map(|p| (p[0], p[1])).filter(|(a, b)| a != b).collect();
    if lines.is_empty() {
        return Err("The path must have two different points".into());
    }
    // The direction changes slowly, so a value for each 8 pixels is enough.
    const CELL: usize = 8;
    let (w, h) = (s.w as usize, s.h as usize);
    let field = Buf::<2>::from_rows(ctx, w.div_ceil(CELL) + 1, h.div_ceil(CELL) + 1, |j, row| {
        for (i, o) in row.iter_mut().enumerate() {
            let (x, y) = ((i * CELL) as f32, (j * CELL) as f32);
            let mut sum = [0.0f32; 2];
            for ((ax, ay), (bx, by)) in &lines {
                let (dx, dy) = (bx - ax, by - ay);
                let len = dx.hypot(dy);
                let t = (((x - ax) * dx + (y - ay) * dy) / (len * len)).clamp(0.0, 1.0);
                let (ex, ey) = (ax + dx * t - x, ay + dy * t - y);
                // A near part of the path decides, and a long part counts more than a short one.
                let k = len.sqrt() / (ex * ex + ey * ey + 1.0);
                sum[0] += dx / len * k;
                sum[1] += dy / len * k;
            }
            let len = sum[0].hypot(sum[1]).max(1e-9);
            *o = [sum[0] / len, sum[1] / len];
        }
    })?;
    let img = Img::premul(s);
    let sampler = Sampler { img: &img, edge: Edge::Repeat };
    let count = (speed.ceil() as i32).clamp(2, 96);
    let taper = v.float("taper") / 100.0;
    let start = if v.bool("centered") { -0.5 } else { -1.0 };
    let steps: Vec<(f32, f32)> = (0..=count)
        .map(|i| {
            let u = i as f32 / count as f32;
            // The end of the trail is weaker. A centered blur has two ends.
            let end = if start == -0.5 { (2.0 * u - 1.0).abs() } else { 1.0 - u };
            ((start + u) * speed, 1.0 - taper * end)
        })
        .collect();
    let total = 1.0 / steps.iter().map(|s| s.1).sum::<f32>().max(1e-6);
    surface_rows(ctx, w, h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (u, t) = (px / CELL as f32, py / CELL as f32);
            let (i, j) = (u as usize, t as usize);
            let (fu, ft) = (u - i as f32, t - j as f32);
            let at = |i: usize, j: usize| field.px[j * field.w + i];
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
            let dir: [f32; 2] = std::array::from_fn(|n| (a[n] * (1.0 - fu) + b[n] * fu) * (1.0 - ft) + (c[n] * (1.0 - fu) + d[n] * fu) * ft);
            let mut sum = [0.0f32; 4];
            for (r, k) in &steps {
                let p = sampler.bilinear(px + dir[0] * r, py + dir[1] * r);
                for c in 0..4 {
                    sum[c] += p[c] * k;
                }
            }
            store(sum.map(|v| v * total), o);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::super::img::surface_from;
    use super::super::random::hash;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::{Value, json};

    fn run_with(id: &str, s: &Surface, p: Value, ctx: &FilterContext) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), ctx).unwrap()
    }

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        run_with(id, s, p, &FilterContext::default())
    }

    fn grain(w: usize, h: usize) -> Surface {
        surface_from(w, h, (0..w * h).flat_map(|i| [(hash(&[i as i32]) >> 24) as u8; 3].into_iter().chain([255])).collect())
    }

    /// The mean change of the red channel in a rectangle.
    fn change(a: &Surface, b: &Surface, x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> f64 {
        let list: Vec<f64> =
            y.flat_map(|y| x.clone().map(move |x| (x, y))).map(|(x, y)| a.get_pixel(x, y).r.abs_diff(b.get_pixel(x, y).r) as f64).collect();
        list.iter().sum::<f64>() / list.len() as f64
    }

    #[test]
    fn a_bright_point_becomes_the_shape_of_the_iris() {
        let mut s = Surface::new(61, 61, Rgba8::black());
        s.set_pixel(30, 30, Rgba8::white());
        let p = json!({"radius": 10, "shape": "square", "brightness": 100, "threshold": 200, "rotation": 45});
        let out = run("filter.blur.lensBlur", &s, p);
        // A square with the corners at the radius 10, turned by 45 degrees: 14 pixels wide.
        let lit = |x: u32, y: u32| out.get_pixel(x, y).r > 5;
        assert!(lit(30, 30) && lit(24, 24) && lit(36, 36) && lit(36, 30));
        assert!(!lit(39, 30) && !lit(30, 39) && !lit(21, 21));
        let circle = json!({"radius": 10, "bladeCurvature": 100, "brightness": 100, "threshold": 200});
        let out = run("filter.blur.lensBlur", &s, circle);
        assert!([(39, 30), (30, 39), (30, 21), (21, 30)].iter().all(|&(x, y)| out.get_pixel(x, y).r > 5));
    }

    #[test]
    fn the_depth_map_selects_the_sharp_distance() {
        let s = grain(60, 40);
        let map = surface_from(60, 40, (0..2400).flat_map(|i| [if i % 60 < 30 { 200 } else { 20 }; 3].into_iter().chain([255])).collect());
        let ctx = FilterContext { map: Some(&map), ..Default::default() };
        let out = run_with("filter.blur.lensBlur", &s, json!({"source": "layerMask", "focalDistance": 200, "radius": 6}), &ctx);
        assert_eq!(change(&s, &out, 0..30, 0..40), 0.0);
        assert!(change(&s, &out, 30..60, 0..40) > 20.0);
        let out = run_with("filter.blur.lensBlur", &s, json!({"source": "layerMask", "focalDistance": 55, "radius": 6, "invert": true}), &ctx);
        assert_eq!(change(&s, &out, 0..30, 0..40), 0.0);
        assert_eq!(run("filter.blur.lensBlur", &s, json!({"radius": 0})).data, s.data);
    }

    #[test]
    fn each_gallery_filter_keeps_its_sharp_area() {
        let s = grain(100, 100);
        let out = run("filter.blur.tiltShift", &s, json!({"focus": 50, "band": 20, "radius": 3}));
        assert_eq!(change(&s, &out, 0..100, 41..59), 0.0);
        assert!(change(&s, &out, 0..100, 0..10) > 20.0 && change(&s, &out, 0..100, 90..100) > 20.0);
        let out = run("filter.blur.tiltShift", &s, json!({"focus": 50, "band": 20, "radius": 3, "angle": 90}));
        assert_eq!(change(&s, &out, 41..59, 0..100), 0.0);
        let out = run("filter.blur.irisBlur", &s, json!({"radius": 5, "radiusX": 40, "radiusY": 20}));
        assert!(change(&s, &out, 40..60, 45..55) == 0.0 && change(&s, &out, 0..100, 0..20) > 20.0);
        let out = run("filter.blur.spinBlur", &s, json!({"angle": 30, "radiusX": 30, "radiusY": 30}));
        assert!(change(&s, &out, 0..100, 0..19) == 0.0 && change(&s, &out, 35..45, 35..45) > 20.0);
        let pins = json!({"pins": [{"x": 0, "y": 50, "blur": 0}, {"x": 100, "y": 50, "blur": 8}]});
        let out = run("filter.blur.fieldBlur", &s, pins);
        assert!(change(&s, &out, 0..5, 45..55) < 8.0 && change(&s, &out, 90..100, 45..55) > 20.0);
    }

    #[test]
    fn a_path_blur_follows_the_direction_of_the_path() {
        let mut s = Surface::new(80, 60, Rgba8::black());
        for y in 0..60 {
            s.set_pixel(40, y, Rgba8::white());
        }
        // The line has the same direction as the path, so nothing changes.
        let along = run("filter.blur.pathBlur", &s, json!({"path": [[50, 0], [50, 100]], "speed": 20}));
        assert!(change(&s, &along, 0..80, 0..60) < 0.1);
        let across = run("filter.blur.pathBlur", &s, json!({"path": [[0, 50], [100, 50]], "speed": 20}));
        assert!(across.get_pixel(33, 30).r > 5 && across.get_pixel(47, 30).r > 5 && across.get_pixel(25, 30).r == 0);
        let trail = run("filter.blur.pathBlur", &s, json!({"path": [[0, 50], [100, 50]], "speed": 20, "centered": false}));
        assert!(trail.get_pixel(55, 30).r > 5 && trail.get_pixel(35, 30).r == 0);
        assert!(
            find("filter.blur.pathBlur")
                .unwrap()
                .values(&json!({"path": [[1, 2]]}))
                .and_then(|v| path_blur(&s, &v, &FilterContext::default()))
                .is_err()
        );
    }

    #[test]
    fn noise_returns_the_grain_of_blurred_areas() {
        let s = Surface::new(50, 50, Rgba8::new(120, 120, 120, 255));
        assert_eq!(run("filter.blur.fieldBlur", &s, json!({})).data, s.data);
        let out = run("filter.blur.fieldBlur", &s, json!({"noise": 20}));
        assert!(change(&s, &out, 0..50, 0..50) > 4.0);
        assert!(out.data.chunks(4).all(|p| p[0] == p[1] && p[3] == 255));
    }
}
