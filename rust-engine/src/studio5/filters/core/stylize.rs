//! The filters of the menu Filter > Stylize.

use rayon::prelude::*;

use super::super::registry::{Alias, FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::conv::gaussian;
use super::img::{Buf, Edge, Img, Plane, Px, Sampler, byte, luma, map_color, surface_rows, unpremul};
use super::morph::{Shape, extreme};
use super::pixelate::{halftone, pick};
use super::random::{Row, hash, unit};
use crate::rt_core::raster::Surface;

const SEED: ParamSpec = ParamSpec::int("seed", "Seed", Unit::None, 0, 999_999, 1);

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.diffuse",
            label: "Diffuse…",
            category: "Stylize",
            description: "Exchange near pixels at random, like frosted glass",
            params: &[ParamSpec::choice("mode", "Mode", &["normal", "darkenOnly", "lightenOnly", "anisotropic"], 0), SEED],
            run: diffuse,
        },
        traits: Traits { reach: |_| Reach::Pixels(9), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.emboss",
            label: "Emboss…",
            category: "Stylize",
            description: "Show the image as a gray relief with light from one side",
            params: &[
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 135.0),
                ParamSpec::float("height", "Height", Unit::Pixels, 1.0, 100.0, 3.0),
                ParamSpec::float("amount", "Amount", Unit::Percent, 1.0, 500.0, 100.0),
            ],
            run: emboss,
        },
        traits: Traits { reach: |v| Reach::Pixels((v.float("height") * 0.5).ceil() as u32 + 2), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.findEdges",
            label: "Find Edges",
            category: "Stylize",
            description: "Draw the edges of each channel as dark lines on white",
            params: &[],
            run: |s, _, ctx| edges(s, ctx, |g| 1.0 - g),
        },
        traits: Traits { reach: |_| Reach::Pixels(1), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.glowingEdges",
            label: "Glowing Edges…",
            category: "Stylize",
            description: "Draw the edges as bright lines on black",
            params: &[
                ParamSpec::int("edgeWidth", "Edge Width", Unit::Pixels, 1, 14, 2),
                ParamSpec::int("edgeBrightness", "Edge Brightness", Unit::None, 0, 20, 6),
                ParamSpec::int("smoothness", "Smoothness", Unit::None, 1, 15, 5),
            ],
            run: glowing_edges,
        },
        traits: Traits { reach: |v| Reach::Pixels(v.int("edgeWidth") as u32 + 20), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.halftone",
            label: "Halftone…",
            category: "Stylize",
            description: "Draw the image with black dots on white",
            params: &[
                ParamSpec::int("cell", "Cell Size", Unit::Pixels, 2, 128, 8),
                ParamSpec::float("angle", "Screen Angle", Unit::Degrees, -360.0, 360.0, 45.0),
            ],
            run: |s, v, ctx| halftone(s, ctx, v.float("cell"), v.float("angle")),
        },
        traits: Traits { reach: |v| Reach::Pixels(2 * v.int("cell") as u32 + 3), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.oilPaint",
            label: "Oil Paint…",
            category: "Stylize",
            description: "Paint the image with strokes that follow its shapes",
            params: &[
                ParamSpec::float("stylization", "Stylization", Unit::None, 0.1, 10.0, 4.0),
                ParamSpec::float("cleanliness", "Cleanliness", Unit::None, 0.0, 10.0, 5.0),
                ParamSpec::float("scale", "Scale", Unit::None, 0.1, 10.0, 1.0),
                ParamSpec::float("bristleDetail", "Bristle Detail", Unit::None, 0.0, 10.0, 5.0),
                ParamSpec::bool("lighting", "Lighting", true),
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, -60.0),
                ParamSpec::float("shine", "Shine", Unit::None, 0.0, 10.0, 1.3),
            ],
            run: oil_paint,
        },
        traits: Traits { aliases: &[Alias { old: "radius", new: "stylization", factor: 2.5 }], reach: |_| Reach::Pixels(64), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.solarize",
            label: "Solarize…",
            category: "Stylize",
            description: "Invert the values above a threshold",
            params: &[ParamSpec::int("threshold", "Threshold", Unit::None, 0, 255, 128)],
            run: |s, v, ctx| {
                let t = v.int("threshold") as f32 / 255.0;
                map_color(ctx, s, |c, _, _| c.map(|v| if v > t + 1e-4 { 1.0 - v } else { v }))
            },
        },
        traits: Traits::POINT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.tiles",
            label: "Tiles…",
            category: "Stylize",
            description: "Cut the image into tiles and move each one a little",
            params: &[
                ParamSpec::int("numberOfTiles", "Number of Tiles", Unit::None, 1, 99, 10),
                ParamSpec::int("maximumOffset", "Maximum Offset", Unit::Percent, 1, 99, 10),
                ParamSpec::choice("fillWith", "Fill Empty Area With", &["background", "foreground", "inverse", "unaltered"], 0),
                SEED,
            ],
            run: tiles,
        },
        traits: Traits::DEFAULT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.traceContour",
            label: "Trace Contour…",
            category: "Stylize",
            description: "Draw thin lines where the channels cross a level",
            params: &[ParamSpec::int("level", "Level", Unit::None, 0, 255, 128), ParamSpec::choice("edge", "Edge", &["lower", "upper"], 1)],
            run: trace_contour,
        },
        traits: Traits { reach: |_| Reach::Pixels(1), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.stylize.wind",
            label: "Wind…",
            category: "Stylize",
            description: "Draw thin horizontal lines at the edges, as if wind blows",
            params: &[
                ParamSpec::choice("method", "Method", &["wind", "blast", "stagger"], 0),
                ParamSpec::choice("direction", "Direction", &["fromRight", "fromLeft"], 0),
                SEED,
            ],
            run: wind,
        },
        traits: Traits { reach: |_| Reach::Pixels(100), ..Traits::DEFAULT },
    },
];

fn diffuse(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let mode = v.choice("mode");
    let (w, h) = (s.w as usize, s.h as usize);
    if mode == 3 {
        // Smooth along the direction with the smallest change.
        let img = Img::premul(s);
        let flow = flow(ctx, &img, 1.0)?;
        let sampler = Sampler { img: &img, edge: Edge::Repeat };
        return surface_rows(ctx, w, h, |y, row| {
            for (x, o) in row.chunks_exact_mut(4).enumerate() {
                let t = flow.px[y * w + x];
                let mut sum = [0.0f32; 4];
                for i in -2..=2 {
                    let p = sampler.bilinear(x as f32 + 0.5 + t[0] * i as f32, y as f32 + 0.5 + t[1] * i as f32);
                    (0..4).for_each(|c| sum[c] += p[c] * 0.2);
                }
                super::img::store(sum, o);
            }
        });
    }
    let f = ctx.frame_for(w, h);
    let (fx, fy) = (f.x.round() as i32, f.y.round() as i32);
    let seed = ctx.seed_for(v);
    surface_rows(ctx, w, h, |y, row| {
        let r = Row::new(seed, y as i32 + fy, 0);
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let n = pick(r, x as i32 + fx, 9);
            let sx = (x as i32 + n % 3 - 1).clamp(0, w as i32 - 1) as usize;
            let sy = (y as i32 + n / 3 - 1).clamp(0, h as i32 - 1) as usize;
            let (p, q) = (&s.data[(y * w + x) * 4..][..4], &s.data[(sy * w + sx) * 4..][..4]);
            let tone = |p: &[u8]| luma(p[0] as f32, p[1] as f32, p[2] as f32);
            let use_it = match mode {
                0 => true,
                1 => q[3] > 0 && tone(q) < tone(p),
                _ => q[3] > 0 && tone(q) > tone(p),
            };
            o.copy_from_slice(if use_it { q } else { p });
        }
    })
}

fn emboss(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let img = Img::premul(s);
    let (sin, cos) = v.float("angle").to_radians().sin_cos();
    let d = v.float("height") * 0.5;
    let (dx, dy) = (cos * d, -sin * d);
    let k = v.float("amount") / 100.0;
    let sampler = Sampler { img: &img, edge: Edge::Repeat };
    let w = img.w;
    surface_rows(ctx, w, img.h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let own = unpremul(img.px[y * w + x]);
            let read = |a: f32, b: f32| {
                let p = sampler.bilinear(x as f32 + 0.5 + a, y as f32 + 0.5 + b);
                if p[3] > 0.004 { unpremul(p) } else { own }
            };
            // The side toward the light is bright when the surface goes up away from it.
            let (lit, dark) = (read(dx, dy), read(-dx, -dy));
            for c in 0..3 {
                o[c] = byte(128.0 / 255.0 + k * (dark[c] - lit[c]));
            }
            o[3] = s.data[(y * w + x) * 4 + 3];
        }
    })
}

/// The slope of each channel (Sobel). `tone` makes the result from a slope of 0 to 1.
fn edges(s: &Surface, ctx: &FilterContext, tone: impl Fn(f32) -> f32 + Sync) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    surface_rows(ctx, w, h, |y, row| {
        let line = |y: usize| &s.data[y * w * 4..(y + 1) * w * 4];
        let (a, b, c) = (line(y.saturating_sub(1)), line(y), line((y + 1).min(h - 1)));
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (l, r) = (x.saturating_sub(1) * 4, (x + 1).min(w - 1) * 4);
            let own = &b[x * 4..x * 4 + 4];
            for i in 0..3 {
                // A transparent neighbor has no color, so it counts as the pixel itself.
                let v = |line: &[u8], at: usize| if line[at + 3] == 0 { own[i] } else { line[at + i] } as f32;
                let gx = v(a, r) + 2.0 * v(b, r) + v(c, r) - v(a, l) - 2.0 * v(b, l) - v(c, l);
                let gy = v(c, l) + 2.0 * v(c, x * 4) + v(c, r) - v(a, l) - 2.0 * v(a, x * 4) - v(a, r);
                o[i] = byte(tone((gx.hypot(gy) / 255.0).min(1.0)));
            }
            o[3] = own[3];
        }
    })
}

fn glowing_edges(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let soft = gaussian(ctx, &Img::premul(s), v.float("smoothness") * 0.3)?.surface();
    let k = v.float("edgeBrightness") / 4.0;
    let lines = edges(&soft, ctx, |g| (g * k).min(1.0))?;
    let wide = extreme(ctx, &lines, (v.float("edgeWidth") - 1.0) * 0.5, Shape::Round, true)?;
    let mut out = gaussian(ctx, &Img::premul(&wide), 0.4)?.surface();
    out.data.chunks_exact_mut(4).zip(s.data.chunks_exact(4)).for_each(|(o, p)| o[3] = p[3]);
    Ok(out)
}

/// The direction with the smallest change at each pixel, as a vector with the length 1.
fn flow(ctx: &FilterContext, img: &Img, sigma: f32) -> Result<Buf<2>, String> {
    let tone: Plane = img.luma_plane();
    let w = img.w;
    let tensor = Buf::<4>::from_rows(ctx, w, img.h, |y, row| {
        let (a, b, c) = (tone.row_clamped(y as isize - 1), tone.row(y), tone.row_clamped(y as isize + 1));
        for (x, o) in row.iter_mut().enumerate() {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let gx = a[r][0] + 2.0 * b[r][0] + c[r][0] - a[l][0] - 2.0 * b[l][0] - c[l][0];
            let gy = c[l][0] + 2.0 * c[x][0] + c[r][0] - a[l][0] - 2.0 * a[x][0] - a[r][0];
            *o = [gx * gx, gx * gy, gy * gy, 0.0];
        }
    })?;
    Ok(gaussian(ctx, &tensor, sigma)?.map(|[xx, xy, yy, _]| {
        // The angle of the largest change is 0.5 * atan2(2 xy, xx - yy).
        let a = 0.5 * (2.0 * xy).atan2(xx - yy);
        [-a.sin(), a.cos()]
    }))
}

/// A line that follows the direction field from a pixel to both sides.
struct Stroke<'a> {
    flow: &'a Buf<2>,
    steps: i32,
}

impl Stroke<'_> {
    /// Calls `visit(x, y, t)` for each point of the line. `t` goes from 0 to 1 at the ends.
    #[inline(always)]
    fn along(&self, x: usize, y: usize, step: f32, mut visit: impl FnMut(f32, f32, f32)) {
        let (w, h) = (self.flow.w, self.flow.h);
        visit(x as f32 + 0.5, y as f32 + 0.5, 0.0);
        for side in [-1.0f32, 1.0] {
            let (mut px, mut py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut dir = self.flow.px[y * w + x].map(|v| v * side);
            for i in 1..=self.steps {
                px += dir[0] * step;
                py += dir[1] * step;
                let (ix, iy) = ((px.max(0.0) as usize).min(w - 1), (py.max(0.0) as usize).min(h - 1));
                let t = self.flow.px[iy * w + ix];
                // The field has no sign, so take the one that continues the line.
                let s = if t[0] * dir[0] + t[1] * dir[1] < 0.0 { -1.0 } else { 1.0 };
                dir = [t[0] * s, t[1] * s];
                visit(px, py, i as f32 / self.steps as f32);
            }
        }
    }
}

fn oil_paint(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let img = Img::premul(s);
    let (w, h) = (img.w, img.h);
    let k = v.scale();
    let flow = flow(ctx, &img, (1.0 + v.float("cleanliness") * 0.8) * k)?;
    ctx.report(0.2);
    // The strokes: an average along the direction of the shapes.
    let steps = ((v.float("stylization") * 1.6 * k).ceil() as i32).max(1);
    let stroke = Stroke { flow: &flow, steps };
    let sampler = Sampler { img: &img, edge: Edge::Repeat };
    let paint = Img::from_rows(ctx, w, h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let (mut sum, mut n) = ([0.0f32; 4], 0.0f32);
            stroke.along(x, y, 1.0, |px, py, t| {
                let g = 1.0 - 0.7 * t * t;
                let p: Px = sampler.bilinear(px, py);
                (0..4).for_each(|c| sum[c] += p[c] * g);
                n += g;
            });
            *o = sum.map(|v| v / n);
        }
    })?;
    ctx.report(0.6);
    let shine = v.float("shine") / 10.0;
    if !v.bool("lighting") || shine <= 0.0 {
        return Ok(paint.surface());
    }
    // The bristles: random grain, smooth along the same direction, that throws light.
    let f = ctx.frame_for(w, h);
    let size = (v.float("scale") * k).max(0.3);
    let grain = Img::from_rows(ctx, w, h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let at = |p: f32| (p / size).floor() as i32;
            let n = unit(&[11, at(x as f32 + f.x), at(y as f32 + f.y)]);
            *o = [n, n, n, 1.0];
        }
    })?;
    let grain_at = Sampler { img: &grain, edge: Edge::Repeat };
    let height = Plane::from_rows(ctx, w, h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let (mut sum, mut n) = (0.0f32, 0.0f32);
            stroke.along(x, y, 1.5, |px, py, _| {
                sum += grain_at.bilinear(px, py)[0];
                n += 1.0;
            });
            *o = [sum / n];
        }
    })?;
    let height = gaussian(ctx, &height, 0.4 + (10.0 - v.float("bristleDetail")) * 0.12)?;
    ctx.report(0.9);
    let (sin, cos) = v.float("angle").to_radians().sin_cos();
    surface_rows(ctx, w, h, |y, row| {
        let (a, b, c) = (height.row_clamped(y as isize - 1), height.row(y), height.row_clamped(y as isize + 1));
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let gx = b[(x + 1).min(w - 1)][0] - b[x.saturating_sub(1)][0];
            let gy = c[x][0] - a[x][0];
            let light = 1.0 + (gx * cos - gy * sin) * shine * 8.0;
            let p = paint.px[y * w + x];
            super::img::store([p[0] * light, p[1] * light, p[2] * light, p[3]].map(|v| v.clamp(0.0, p[3].max(0.0))), o);
        }
    })
}

fn tiles(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let f = ctx.frame_for(w, h);
    // The number of tiles in the shorter direction, as in Photoshop.
    let size = (f.w.min(f.h) / v.float("numberOfTiles")).max(1.0);
    let most = v.float("maximumOffset") / 100.0 * size;
    let seed = ctx.seed_for(v) as i32;
    let fill = v.choice("fillWith");
    let (fg, bg) = (ctx.foreground, ctx.background);
    let shift = |i: i32, j: i32, c: i32| ((unit(&[seed, i, j, c]) * 2.0 - 1.0) * most).round() as i32;
    surface_rows(ctx, w, h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let p = &s.data[(y * w + x) * 4..][..4];
            let (px, py) = (x as f32 + 0.5 + f.x, y as f32 + 0.5 + f.y);
            let (i, j) = ((px / size).floor() as i32, (py / size).floor() as i32);
            let color = match fill {
                0 => [bg.r, bg.g, bg.b],
                1 => [fg.r, fg.g, fg.b],
                2 => [255 - p[0], 255 - p[1], 255 - p[2]],
                _ => [p[0], p[1], p[2]],
            };
            o.copy_from_slice(&[color[0], color[1], color[2], p[3]]);
            // Near tiles can cover this pixel. The one with the largest random number is on top.
            let mut top = 0;
            for (ti, tj) in (-1..=1).flat_map(|b| (-1..=1).map(move |a| (i + a, j + b))) {
                let (sx, sy) = (x as i32 - shift(ti, tj, 0), y as i32 - shift(ti, tj, 1));
                let inside = ((sx as f32 + 0.5 + f.x) / size).floor() as i32 == ti && ((sy as f32 + 0.5 + f.y) / size).floor() as i32 == tj;
                let level = hash(&[seed, ti, tj, 5]) | 1;
                if inside && level > top && sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h {
                    top = level;
                    o.copy_from_slice(&s.data[(sy as usize * w + sx as usize) * 4..][..4]);
                }
            }
        }
    })
}

fn trace_contour(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let level = v.int("level") as u8;
    let upper = v.choice("edge") == 1;
    let (w, h) = (s.w as usize, s.h as usize);
    surface_rows(ctx, w, h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let at = |x: usize, y: usize, c: usize| s.data[(y * w + x) * 4 + c];
            for c in 0..3 {
                let high = |x: usize, y: usize| at(x, y, c) >= level;
                let own = high(x, y);
                let crosses = [(x.saturating_sub(1), y), ((x + 1).min(w - 1), y), (x, y.saturating_sub(1)), (x, (y + 1).min(h - 1))]
                    .iter()
                    // A transparent pixel has a color that nobody sees, so it makes no contour.
                    .any(|&(i, j)| at(i, j, 3) > 0 && high(i, j) != own);
                o[c] = if crosses && own == upper { 0 } else { 255 };
            }
            o[3] = at(x, y, 3);
        }
    })
}

fn wind(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let method = v.choice("method");
    let (most, power) = [(26.0f32, 0.75f32), (90.0, 0.95), (40.0, 0.85)][method];
    let most = most * v.scale();
    let left = v.choice("direction") == 1;
    let f = ctx.frame_for(w, h);
    let seed = ctx.seed_for(v) as i32;
    let mut out = s.clone_surface();
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let line = &s.data[y * w * 4..(y + 1) * w * 4];
        let yy = (y as f32 + f.y).round() as i32;
        let at = |i: usize| if left { i } else { w - 1 - i };
        // A line that carries the color of an edge in the direction of the wind.
        let (mut carry, mut rest, mut len) = ([0.0f32; 3], 0.0f32, 1.0f32);
        for i in 0..w {
            let x = at(i);
            let p = &line[x * 4..x * 4 + 4];
            let c = [p[0] as f32, p[1] as f32, p[2] as f32];
            if i > 0 {
                let q = &line[at(i - 1) * 4..][..4];
                let step = luma(q[0] as f32 - c[0], q[1] as f32 - c[1], q[2] as f32 - c[2]);
                let xx = (x as f32 + f.x).round() as i32;
                // Bright pixels blow into dark areas. A wider step starts a line more often.
                if step > 12.0 && q[3] > 0 && unit(&[seed, xx, yy]) < 0.35 + step / 400.0 {
                    len = (most * (0.2 + 0.8 * unit(&[seed, xx, yy, 1]))).max(1.0);
                    rest = len;
                    carry = [q[0] as f32, q[1] as f32, q[2] as f32];
                }
            }
            if rest > 0.0 {
                let k = rest / len * power;
                let shift = if method == 2 { (unit(&[seed, yy / 3, 4]) * 6.0 * v.scale()) as usize } else { 0 };
                let t = at((i + shift).min(w - 1));
                let old = [row[t * 4], row[t * 4 + 1], row[t * 4 + 2]].map(|v| v as f32);
                if row[t * 4 + 3] > 0 {
                    for c in 0..3 {
                        row[t * 4 + c] = old[c].max(old[c] + (carry[c] - old[c]) * k).min(255.0) as u8;
                    }
                }
                rest -= 1.0;
            }
        }
    });
    ctx.check()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::{Value, json};

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), &FilterContext::default()).unwrap()
    }

    /// Dark on the left, bright on the right.
    fn step() -> Surface {
        let mut s = Surface::new(40, 30, Rgba8::new(40, 40, 40, 255));
        for y in 0..30 {
            for x in 20..40 {
                s.set_pixel(x, y, Rgba8::new(200, 200, 200, 255));
            }
        }
        s
    }

    #[test]
    fn emboss_is_gray_on_flat_areas_and_follows_the_light() {
        let out = run("filter.stylize.emboss", &step(), json!({"angle": 0, "height": 2, "amount": 50}));
        assert_eq!(out.get_pixel(5, 5), Rgba8::new(128, 128, 128, 255));
        // The light comes from the right, so an edge that goes up to the right is dark.
        assert_eq!(out.get_pixel(20, 5).r, 128 - 80);
        let back = run("filter.stylize.emboss", &step(), json!({"angle": 180, "height": 2, "amount": 50}));
        assert_eq!(back.get_pixel(20, 5).r, 128 + 80);
    }

    #[test]
    fn edges_solarize_and_contours_have_known_values() {
        let out = run("filter.stylize.findEdges", &step(), json!({}));
        assert_eq!((out.get_pixel(5, 5).r, out.get_pixel(20, 5).r), (255, 0));
        let glow = run("filter.stylize.glowingEdges", &step(), json!({}));
        assert!(glow.get_pixel(3, 5).r == 0 && glow.get_pixel(20, 15).r > 100);
        let sol = run("filter.stylize.solarize", &step(), json!({}));
        assert_eq!((sol.get_pixel(5, 5).r, sol.get_pixel(25, 5).r), (40, 55));
        let sol = run("filter.stylize.solarize", &Surface::new(1, 1, Rgba8::new(128, 129, 0, 255)), json!({"threshold": 128}));
        assert_eq!(sol.get_pixel(0, 0), Rgba8::new(128, 126, 0, 255));
        let up = run("filter.stylize.traceContour", &step(), json!({"level": 100}));
        assert_eq!([18, 19, 20, 21].map(|x| up.get_pixel(x, 5).r), [255, 255, 0, 255]);
        let low = run("filter.stylize.traceContour", &step(), json!({"level": 100, "edge": "lower"}));
        assert_eq!([18, 19, 20, 21].map(|x| low.get_pixel(x, 5).r), [255, 0, 255, 255]);
    }

    #[test]
    fn diffuse_uses_only_near_pixels() {
        let s = step();
        let out = run("filter.stylize.diffuse", &s, json!({}));
        assert!((0..30).all(|y| out.get_pixel(18, y).r == 40 && out.get_pixel(21, y).r == 200));
        assert!((0..30).any(|y| out.get_pixel(19, y).r == 200) && (0..30).any(|y| out.get_pixel(20, y).r == 40));
        let dark = run("filter.stylize.diffuse", &s, json!({"mode": "darkenOnly"}));
        assert!(dark.data.iter().zip(&s.data).all(|(a, b)| a <= b));
        let light = run("filter.stylize.diffuse", &s, json!({"mode": "lightenOnly"}));
        assert!(light.data.iter().zip(&s.data).all(|(a, b)| a >= b));
    }

    #[test]
    fn wind_blows_from_the_right_to_the_left() {
        let s = step();
        let out = run("filter.stylize.wind", &s, json!({"method": "blast"}));
        let left = (0..30).filter(|&y| out.get_pixel(17, y).r > 60).count();
        assert!(left > 8, "{left}");
        assert!((0..30).all(|y| out.get_pixel(30, y).r == 200));
        assert_eq!(run("filter.stylize.wind", &s, json!({"direction": "fromLeft"})).data, s.data, "no bright pixel on the left");
    }

    #[test]
    fn tiles_move_blocks_of_the_image() {
        let mut s = Surface::blank(100, 100);
        for y in 0..100 {
            for x in 0..100 {
                s.set_pixel(x, y, Rgba8::new(x as u8, y as u8, 0, 255));
            }
        }
        let out = run("filter.stylize.tiles", &s, json!({"numberOfTiles": 5, "maximumOffset": 20, "fillWith": "unaltered"}));
        let moved = |x: u32, y: u32| (out.get_pixel(x, y).r as i32 - x as i32, out.get_pixel(x, y).g as i32 - y as i32);
        assert_eq!(moved(8, 8), moved(11, 12), "one tile moves as a unit");
        assert!((0..5).any(|i| moved(i * 20 + 10, 50) != moved(10, 50)));
        assert!((0..100).all(|i| moved(i, 50).0.abs() <= 4));
    }

    #[test]
    fn oil_paint_keeps_flat_areas_and_smooths_grain() {
        let flat = Surface::new(50, 40, Rgba8::new(90, 120, 150, 255));
        assert_eq!(run("filter.stylize.oilPaint", &flat, json!({"lighting": false})).data, flat.data);
        let noisy = run("filter.noise.addNoise", &flat, json!({"amount": 15}));
        let out = run("filter.stylize.oilPaint", &noisy, json!({"radius": 4, "lighting": false}));
        let dev = |s: &Surface| s.data.chunks(4).map(|p| (p[0] as f64 - 90.0).powi(2)).sum::<f64>();
        assert!(dev(&out) < 0.4 * dev(&noisy));
    }
}
