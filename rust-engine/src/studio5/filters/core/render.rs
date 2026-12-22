//! The filters of the menu Filter > Render.

use super::super::registry::{FilterContext, FilterSpec, MapRequest, ParamSpec, Traits, Unit, Values};
use super::CoreFilter;
use super::conv::gaussian;
use super::img::{Plane, byte, luma, map_color, rgb_f, surface_rows};
use super::random::{hash, to_unit};
use crate::rt_core::raster::Surface;

const SEED: ParamSpec = ParamSpec::int("seed", "Seed", Unit::None, 0, 999_999, 99);
const SCALE: ParamSpec = ParamSpec::float("scale", "Scale", Unit::Percent, 5.0, 1000.0, 100.0);

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.render.clouds",
            label: "Clouds",
            category: "Render",
            description: "Fill the layer with clouds between the foreground and the background color",
            params: &[SCALE, SEED],
            run: |s, v, ctx| {
                let (fg, bg) = colors(ctx);
                clouds(s, v, ctx, |_, t, o| {
                    for c in 0..3 {
                        o[c] = byte(bg[c] + (fg[c] - bg[c]) * t);
                    }
                    o[3] = 255;
                })
            },
        },
        traits: Traits { fills: true, ..Traits::POINT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.render.differenceClouds",
            label: "Difference Clouds",
            category: "Render",
            description: "Mix clouds with the layer by the difference of the colors",
            params: &[SCALE, SEED],
            run: |s, v, ctx| {
                let (fg, bg) = colors(ctx);
                clouds(s, v, ctx, |p, t, o| {
                    for c in 0..3 {
                        o[c] = byte((bg[c] + (fg[c] - bg[c]) * t - p[c] as f32 / 255.0).abs());
                    }
                    o[3] = p[3];
                })
            },
        },
        traits: Traits::POINT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.render.fibers",
            label: "Fibers…",
            category: "Render",
            description: "Fill the layer with vertical fibers in the foreground and the background color",
            params: &[
                ParamSpec::float("variance", "Variance", Unit::None, 1.0, 64.0, 16.0),
                ParamSpec::float("strength", "Strength", Unit::None, 1.0, 64.0, 4.0),
                SEED,
            ],
            run: fibers,
        },
        traits: Traits { fills: true, ..Traits::POINT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.render.lensFlare",
            label: "Lens Flare…",
            category: "Render",
            description: "Add the reflections of a bright light in a camera lens",
            params: &[
                ParamSpec::int("brightness", "Brightness", Unit::Percent, 10, 300, 100),
                ParamSpec::float("centerX", "Center X", Unit::Percent, -100.0, 200.0, 35.0),
                ParamSpec::float("centerY", "Center Y", Unit::Percent, -100.0, 200.0, 35.0),
                ParamSpec::choice("lens", "Lens Type", &["zoom50to300", "prime35", "prime105", "moviePrime"], 0),
            ],
            run: lens_flare,
        },
        traits: Traits::POINT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.render.lightingEffects",
            label: "Lighting Effects…",
            category: "Render",
            description: "Light the layer with a point, spot or infinite light and an optional relief",
            params: &[
                ParamSpec::choice("light", "Light Type", &["point", "spot", "infinite"], 1),
                ParamSpec::color("color", "Color", [255, 255, 255]),
                ParamSpec::float("intensity", "Intensity", Unit::None, -100.0, 100.0, 35.0),
                ParamSpec::float("hotspot", "Hotspot", Unit::Percent, 0.0, 100.0, 45.0),
                ParamSpec::float("centerX", "Center X", Unit::Percent, -100.0, 200.0, 50.0),
                ParamSpec::float("centerY", "Center Y", Unit::Percent, -100.0, 200.0, 50.0),
                ParamSpec::float("radius", "Radius", Unit::Percent, 1.0, 400.0, 70.0),
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 45.0),
                ParamSpec::float("elevation", "Elevation", Unit::Degrees, 5.0, 90.0, 55.0),
                ParamSpec::float("exposure", "Exposure", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("gloss", "Gloss", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("metallic", "Metallic", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("ambience", "Ambience", Unit::None, -100.0, 100.0, 15.0),
                ParamSpec::color("ambientColor", "Ambient Color", [255, 255, 255]),
                ParamSpec::choice("texture", "Texture Channel", &["none", "red", "green", "blue", "luminance", "transparency"], 0),
                ParamSpec::float("height", "Height", Unit::None, 0.0, 100.0, 50.0),
                ParamSpec::bool("whiteIsHigh", "White Is High", true),
            ],
            run: lighting,
        },
        // More lights, each one an object with the keys light, color, intensity, hotspot,
        // centerX, centerY, radius, angle and elevation.
        traits: Traits { lists: &["lights"], map: |_| MapRequest::None, ..Traits::DEFAULT },
    },
];

fn colors(ctx: &FilterContext) -> ([f32; 3], [f32; 3]) {
    let (f, b) = (ctx.foreground, ctx.background);
    (rgb_f([f.r, f.g, f.b]), rgb_f([b.r, b.g, b.b]))
}

/// A smooth random surface. Each square of the grid has random values at its corners.
struct Grid {
    /// The size of a square.
    cx: f32,
    cy: f32,
    key: i32,
}

impl Grid {
    /// Adds `gain` times the random surface to a row of pixels that starts at `(x0, y)`.
    fn add_row(&self, x0: f32, y: f32, gain: f32, out: &mut [f32]) {
        let v = y / self.cy;
        let j = v.floor();
        let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let fy = fade(v - j);
        // The values between two rows of corners, for each column of corners in this row.
        let at = |i: i32| {
            let n = |j: i32| to_unit(hash(&[self.key, i, j]));
            let (a, b) = (n(j as i32), n(j as i32 + 1));
            a + (b - a) * fy
        };
        let mut i = (x0 / self.cx).floor() as i32;
        let (mut a, mut b) = (at(i), at(i + 1));
        for (x, o) in out.iter_mut().enumerate() {
            let u = (x0 + x as f32) / self.cx;
            let n = u.floor() as i32;
            if n != i {
                (a, b) = (if n == i + 1 { b } else { at(n) }, at(n + 1));
                i = n;
            }
            *o += gain * (a + (b - a) * fade(u - n as f32));
        }
    }
}

/// Seven layers of noise. Each layer has half the size and half the strength of the last one.
fn clouds(s: &Surface, v: &Values, ctx: &FilterContext, paint: impl Fn(&[u8], f32, &mut [u8]) + Sync) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let f = ctx.frame_for(w, h);
    let seed = ctx.seed_for(v) as i32;
    let size = 192.0 * v.float("scale") / 100.0 * v.scale();
    let grids: Vec<(Grid, f32)> = (0..7)
        .map(|i| (size / (1 << i) as f32, 0.5f32.powi(i + 1)))
        .filter(|(size, _)| *size >= 0.5)
        .enumerate()
        .map(|(i, (size, gain))| (Grid { cx: size, cy: size, key: seed.wrapping_mul(31).wrapping_add(i as i32) }, gain))
        .collect();
    let total: f32 = grids.iter().map(|g| g.1).sum::<f32>().max(1e-6);
    surface_rows(ctx, w, h, |y, row| {
        let mut n = vec![0.0f32; w];
        for (g, gain) in &grids {
            g.add_row(f.x + 0.5, y as f32 + 0.5 + f.y, *gain / total, &mut n);
        }
        for ((o, p), n) in row.chunks_exact_mut(4).zip(s.data[y * w * 4..].chunks_exact(4)).zip(&n) {
            // The sum of many numbers is near 0.5. This stretches it to the full range.
            paint(p, (0.5 + (n - 0.5) * 1.9).clamp(0.0, 1.0), o);
        }
    })
}

/// Long and narrow noise. "Strength" makes the fibers shorter and thinner, and "Variance"
/// makes the color change more along each fiber.
fn fibers(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let f = ctx.frame_for(w, h);
    let (fg, bg) = colors(ctx);
    let seed = ctx.seed_for(v) as i32;
    let k = v.scale();
    let (variance, strength) = (v.float("variance"), v.float("strength"));
    let long = 1600.0 / strength;
    let grids: Vec<(Grid, f32)> = [(1.0f32, 1.0f32, 0.42f32), (2.3, 0.6, 0.3), (6.0, 0.8, 0.18), (17.0, 1.2, 0.10)]
        .iter()
        .enumerate()
        .map(|(i, &(wide, high, gain))| {
            let cy = (long * high * 4.0 / variance.sqrt()).max(1.5) * k;
            (Grid { cx: (wide * k).max(0.5), cy, key: seed.wrapping_mul(17).wrapping_add(i as i32) }, gain)
        })
        .collect();
    let bend = Grid { cx: 40.0 * k, cy: 90.0 * k, key: seed.wrapping_add(4099) };
    let contrast = 1.0 + variance.ln() * 0.45;
    surface_rows(ctx, w, h, |y, row| {
        let py = y as f32 + 0.5 + f.y;
        // The fibers of one row move together a little, so they are not straight lines.
        let mut sway = [0.0f32];
        bend.add_row(20.0 * k, py, 6.0 * k, &mut sway);
        let mut n = vec![0.0f32; w];
        for (g, gain) in &grids {
            g.add_row(f.x + 0.5 + sway[0], py, *gain, &mut n);
        }
        for (o, n) in row.chunks_exact_mut(4).zip(&n) {
            let t = (0.5 + (n - 0.5) * contrast).clamp(0.0, 1.0);
            for c in 0..3 {
                o[c] = byte(bg[c] + (fg[c] - bg[c]) * t);
            }
            o[3] = 255;
        }
    })
}

/// One reflection. `at` is the place on the line from the light (0) through the center of the
/// picture (1). `size` is a part of the smaller side of the picture.
struct Ghost {
    at: f32,
    size: f32,
    color: [f32; 3],
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Bright in the center.
    Glow,
    /// The same brightness everywhere, with a soft edge.
    Disc,
    /// Bright only at the edge.
    Ring,
}

const fn ghost(kind: Kind, at: f32, size: f32, color: [f32; 3]) -> Ghost {
    Ghost { at, size, color, kind }
}

use Kind::{Disc, Glow, Ring};

const ZOOM: &[Ghost] = &[
    ghost(Glow, 0.0, 0.62, [0.55, 0.32, 0.22]),
    ghost(Glow, 0.0, 0.12, [1.3, 1.25, 1.15]),
    ghost(Ring, 0.0, 0.33, [0.32, 0.14, 0.08]),
    ghost(Disc, 0.38, 0.028, [0.20, 0.30, 0.22]),
    ghost(Disc, 0.58, 0.055, [0.12, 0.18, 0.30]),
    ghost(Glow, 0.80, 0.05, [0.32, 0.28, 0.12]),
    ghost(Disc, 1.18, 0.035, [0.30, 0.18, 0.10]),
    ghost(Disc, 1.42, 0.09, [0.06, 0.16, 0.12]),
    ghost(Ring, 1.75, 0.14, [0.12, 0.18, 0.28]),
    ghost(Disc, 2.05, 0.19, [0.07, 0.05, 0.14]),
];
const PRIME_35: &[Ghost] = &[
    ghost(Glow, 0.0, 0.50, [0.50, 0.40, 0.30]),
    ghost(Glow, 0.0, 0.10, [1.4, 1.35, 1.25]),
    ghost(Ring, 0.0, 0.24, [0.25, 0.10, 0.16]),
    ghost(Disc, 0.65, 0.04, [0.10, 0.22, 0.30]),
    ghost(Glow, 1.25, 0.07, [0.26, 0.16, 0.10]),
    ghost(Disc, 1.60, 0.12, [0.06, 0.14, 0.09]),
    ghost(Ring, 2.0, 0.22, [0.14, 0.10, 0.20]),
];
const PRIME_105: &[Ghost] = &[
    ghost(Glow, 0.0, 0.85, [0.42, 0.40, 0.46]),
    ghost(Glow, 0.0, 0.18, [1.5, 1.5, 1.5]),
    ghost(Ring, 0.0, 0.46, [0.16, 0.20, 0.30]),
    ghost(Disc, 1.5, 0.05, [0.18, 0.22, 0.12]),
    ghost(Disc, 2.0, 0.28, [0.05, 0.08, 0.12]),
];
const MOVIE: &[Ghost] = &[
    ghost(Glow, 0.0, 0.40, [0.30, 0.38, 0.70]),
    ghost(Glow, 0.0, 0.09, [1.2, 1.3, 1.5]),
    ghost(Glow, 0.7, 0.05, [0.12, 0.20, 0.42]),
    ghost(Disc, 1.3, 0.04, [0.10, 0.16, 0.36]),
    ghost(Ring, 1.8, 0.11, [0.10, 0.18, 0.40]),
];

fn lens_flare(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let kind = v.choice("lens");
    let power = v.float("brightness") / 100.0;
    let (lx, ly) = (f.w * v.float("centerX") / 100.0 - f.x, f.h * v.float("centerY") / 100.0 - f.y);
    let (mx, my) = (f.w / 2.0 - f.x, f.h / 2.0 - f.y);
    let side = f.w.min(f.h);
    let list: Vec<(f32, f32, f32, &Ghost)> = [ZOOM, PRIME_35, PRIME_105, MOVIE][kind]
        .iter()
        .map(|g| (lx + (mx - lx) * g.at, ly + (my - ly) * g.at, (g.size * side).max(0.5), g))
        .collect();
    map_color(ctx, s, |c, x, y| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let mut sum = [0.0f32; 3];
        for (gx, gy, r, g) in &list {
            let (dx, dy) = (px - gx, py - gy);
            let d = dx.hypot(dy) / r;
            if d >= 1.0 {
                continue;
            }
            let k = match g.kind {
                Glow => (1.0 - d).powi(3),
                Disc => (0.75 + 0.25 * d) * ((1.0 - d) * r * 0.12).min(1.0),
                Ring => {
                    let e = (d - 0.88) / 0.10;
                    (1.0 - e * e).max(0.0)
                }
            };
            (0..3).for_each(|c| sum[c] += g.color[c] * k);
        }
        let (dx, dy) = (px - lx, py - ly);
        let d = dx.hypot(dy) / side;
        if kind == 3 {
            // An anamorphic lens makes a long horizontal line.
            let line = (-(dy.abs() / side * 180.0)).exp() * (1.0 - d * 0.8).max(0.0);
            (0..3).for_each(|c| sum[c] += [0.25, 0.45, 1.0][c] * line);
        } else {
            // The blades of the iris make rays that get thinner away from the light.
            let rays = (dy.atan2(dx) * 3.0).cos().abs().powi(60) * (1.0 - d * 2.6).max(0.0).powi(2);
            (0..3).for_each(|c| sum[c] += 0.55 * rays);
        }
        // Light is added like a second exposure, so white stays white.
        std::array::from_fn(|i| 1.0 - (1.0 - c[i]) * (-sum[i] * power * 1.2).exp())
    })
}

/// One light in pixels of the image.
struct Light {
    kind: usize,
    color: [f32; 3],
    power: f32,
    hotspot: f32,
    x: f32,
    y: f32,
    radius: f32,
    /// The direction from the surface to an infinite light, or the axis of a spot.
    dir: [f32; 3],
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    v.map(|c| c / n)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Light {
    fn new(v: &Values, ctx: &FilterContext, w: usize, h: usize) -> Self {
        let f = ctx.frame_for(w, h);
        let ((sin, cos), (up, flat)) = (v.float("angle").to_radians().sin_cos(), v.float("elevation").to_radians().sin_cos());
        Light {
            kind: v.choice("light"),
            color: rgb_f(v.color("color")),
            power: v.float("intensity") / 35.0,
            hotspot: v.float("hotspot") / 100.0,
            x: f.w * v.float("centerX") / 100.0 - f.x,
            y: f.h * v.float("centerY") / 100.0 - f.y,
            radius: (f.w.max(f.h) * 0.5 * v.float("radius") / 100.0).max(1.0),
            dir: [cos * flat, -sin * flat, up],
        }
    }

    /// The direction to the light and its strength at a place on the surface.
    #[inline(always)]
    fn at(&self, x: f32, y: f32) -> ([f32; 3], f32) {
        if self.kind == 2 {
            return (self.dir, 1.0);
        }
        let high = self.radius * 0.7;
        let place = if self.kind == 0 {
            [self.x, self.y, high]
        } else {
            // A spot stands away from the place that it lights.
            [self.x + self.dir[0] * self.radius, self.y + self.dir[1] * self.radius, self.dir[2] * self.radius]
        };
        let to = [place[0] - x, place[1] - y, place[2]];
        let (dx, dy) = (x - self.x, y - self.y);
        let d = dx.hypot(dy) / self.radius;
        // Inside the hotspot the light has its full strength, then it falls to zero.
        let fall = 1.0 - ((d - self.hotspot) / (1.0 - self.hotspot).max(0.01)).clamp(0.0, 1.0);
        (normalize(to), fall * fall * (3.0 - 2.0 * fall))
    }
}

fn lighting(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let mut lights = vec![Light::new(v, ctx, w, h)];
    if let Some(list) = v.list("lights") {
        let list = list.as_array().filter(|l| l.len() <= 16).ok_or("\"lights\" must be a list with at most 16 lights")?;
        for l in list {
            if !l.is_object() {
                return Err("Each light must be an object".into());
            }
            let more = Values::from_json(LIGHT, l)?.scaled(v.scale());
            lights.push(Light::new(&more, ctx, w, h));
        }
    }
    let texture = v.choice("texture");
    let rise = v.float("height") / 100.0 * 24.0 * v.scale() * if v.bool("whiteIsHigh") { 1.0 } else { -1.0 };
    let relief = if texture == 0 || rise == 0.0 {
        None
    } else {
        let plane = Plane::from_rows(ctx, w, h, |y, row| {
            for (o, p) in row.iter_mut().zip(s.data[y * w * 4..].chunks_exact(4)) {
                let v = match texture {
                    1..=3 => p[texture - 1] as f32,
                    4 => luma(p[0] as f32, p[1] as f32, p[2] as f32),
                    _ => p[3] as f32,
                };
                *o = [v / 255.0];
            }
        })?;
        // A little blur, because the levels of 8-bit values look like steps in the light.
        Some(gaussian(ctx, &plane, 0.8)?)
    };
    let exposure = 2f32.powf(v.float("exposure") / 50.0);
    let gloss = (v.float("gloss") + 100.0) / 200.0;
    let metal = (v.float("metallic") + 100.0) / 200.0;
    let ambient = rgb_f(v.color("ambientColor")).map(|c| c * v.float("ambience") / 100.0);
    let sharp = 2f32.powf(2.0 + gloss * 6.0);
    map_color(ctx, s, |c, x, y| {
        let normal = relief.as_ref().map_or([0.0, 0.0, 1.0], |p| {
            let at = |x: usize, y: usize| p.px[y * w + x][0];
            let gx = at((x + 1).min(w - 1), y) - at(x.saturating_sub(1), y);
            let gy = at(x, (y + 1).min(h - 1)) - at(x, y.saturating_sub(1));
            normalize([-gx * rise * 0.5, -gy * rise * 0.5, 1.0])
        });
        let (mut diffuse, mut shine) = (ambient, [0.0f32; 3]);
        for l in &lights {
            let (dir, power) = l.at(x as f32 + 0.5, y as f32 + 0.5);
            let power = power * l.power;
            if power == 0.0 {
                continue;
            }
            let k = dot(normal, dir).max(0.0) * power;
            // The eye looks from above. The half vector is between the eye and the light.
            let half = normalize([dir[0], dir[1], dir[2] + 1.0]);
            let spec = dot(normal, half).max(0.0).powf(sharp) * power * gloss * gloss;
            for i in 0..3 {
                diffuse[i] += l.color[i] * k;
                shine[i] += l.color[i] * spec;
            }
        }
        std::array::from_fn(|i| {
            // A metal reflects its own color, plastic reflects the color of the light.
            let mirror = 1.0 + (c[i] - 1.0) * metal;
            ((c[i] * diffuse[i] + mirror * shine[i]) * exposure).clamp(0.0, 1.0)
        })
    })
}

const LIGHT: &[ParamSpec] = &[
    ParamSpec::choice("light", "Light Type", &["point", "spot", "infinite"], 1),
    ParamSpec::color("color", "Color", [255, 255, 255]),
    ParamSpec::float("intensity", "Intensity", Unit::None, -100.0, 100.0, 35.0),
    ParamSpec::float("hotspot", "Hotspot", Unit::Percent, 0.0, 100.0, 45.0),
    ParamSpec::float("centerX", "Center X", Unit::Percent, -100.0, 200.0, 50.0),
    ParamSpec::float("centerY", "Center Y", Unit::Percent, -100.0, 200.0, 50.0),
    ParamSpec::float("radius", "Radius", Unit::Percent, 1.0, 400.0, 70.0),
    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 45.0),
    ParamSpec::float("elevation", "Elevation", Unit::Degrees, 5.0, 90.0, 55.0),
];

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::{Value, json};

    fn run(id: &str, s: &Surface, p: Value, ctx: &FilterContext) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), ctx).unwrap()
    }

    fn colors_ctx() -> FilterContext<'static> {
        FilterContext { foreground: Rgba8::new(255, 0, 0, 255), background: Rgba8::new(0, 0, 255, 255), ..Default::default() }
    }

    #[test]
    fn clouds_are_smooth_and_use_both_colors() {
        let ctx = colors_ctx();
        let out = run("filter.render.clouds", &Surface::blank(300, 200), json!({}), &ctx);
        assert!(out.data.chunks(4).all(|p| p[1] == 0 && p[3] == 255 && (p[0] as i32 + p[2] as i32 - 255).abs() <= 1));
        let (lo, hi) = out.data.chunks(4).fold((255, 0), |(l, h), p| (p[0].min(l), p[0].max(h)));
        assert!(lo < 90 && hi > 165, "{lo} {hi}");
        let step = out.data.chunks(4).zip(out.data.chunks(4).skip(1)).enumerate().filter(|(i, _)| i % 300 != 299);
        assert!(step.map(|(_, (a, b))| a[0].abs_diff(b[0])).max().unwrap() < 24);
        assert_ne!(out.data, run("filter.render.clouds", &Surface::blank(300, 200), json!({"seed": 5}), &ctx).data);
        let zero = Surface::new(300, 200, Rgba8::new(0, 0, 0, 255));
        assert_eq!(run("filter.render.differenceClouds", &zero, json!({}), &ctx).data, out.data, "the difference to black");
        // The difference to the same clouds is only the rounding error.
        let same = run("filter.render.differenceClouds", &out, json!({}), &ctx);
        assert!(same.data.chunks(4).all(|p| p[0] <= 1 && p[1] == 0 && p[2] <= 1));
    }

    #[test]
    fn fibers_are_long_in_the_vertical_direction() {
        let out = run("filter.render.fibers", &Surface::blank(200, 200), json!({}), &colors_ctx());
        let at = |x: u32, y: u32| out.get_pixel(x, y).r as i64;
        let along: i64 = (0..199).flat_map(|y| (0..199).map(move |x| (x, y))).map(|(x, y)| (at(x, y) - at(x, y + 1)).abs()).sum();
        let across: i64 = (0..199).flat_map(|y| (0..199).map(move |x| (x, y))).map(|(x, y)| (at(x, y) - at(x + 1, y)).abs()).sum();
        assert!(across > 4 * along, "{across} {along}");
    }

    #[test]
    fn a_flare_is_brightest_at_the_light() {
        let s = Surface::new(200, 160, Rgba8::new(30, 30, 30, 255));
        for lens in ["zoom50to300", "prime35", "prime105", "moviePrime"] {
            let out = run("filter.render.lensFlare", &s, json!({"lens": lens, "centerX": 30, "centerY": 40}), &FilterContext::default());
            assert!(out.get_pixel(60, 64).r > 180, "{lens}");
            assert!(out.get_pixel(190, 5).r < 90, "{lens}");
            assert!(out.data.iter().zip(&s.data).all(|(a, b)| a >= b), "light never makes a pixel darker");
        }
    }

    #[test]
    fn lights_have_a_place_a_color_and_a_relief() {
        let s = Surface::new(120, 120, Rgba8::new(160, 160, 160, 255));
        let ctx = FilterContext::default();
        let id = "filter.render.lightingEffects";
        let p = json!({"light": "point", "centerX": 25, "centerY": 25, "radius": 60, "ambience": 0, "color": "#ff0000", "gloss": -100});
        let out = run(id, &s, p, &ctx);
        assert!(out.get_pixel(30, 30).r > 100 && out.get_pixel(30, 30).g == 0 && out.get_pixel(110, 110).r == 0);
        // An infinite light from above with the default strength does not change flat colors.
        let flat = json!({"light": "infinite", "elevation": 90, "ambience": 0, "gloss": -100});
        assert_eq!(run(id, &s, flat, &ctx).get_pixel(50, 50).r, 160);
        let two = json!({"light": "point", "intensity": 0, "ambience": 0, "gloss": -100, "lights": [{"light": "infinite", "elevation": 90, "color": "#00ff00"}]});
        assert_eq!(run(id, &s, two, &ctx).get_pixel(5, 5), Rgba8::new(0, 160, 0, 255));
        assert!(find(id).unwrap().values(&json!({"lights": [{"radius": 0}]})).and_then(|v| lighting(&s, &v, &ctx)).is_err());
        // The left side of a bright square looks to the left, so light from there makes it bright.
        let mut bump = s.clone_surface();
        for (x, y) in (40..80).flat_map(|y| (40..80).map(move |x| (x, y))) {
            bump.set_pixel(x, y, Rgba8::new(165, 160, 160, 255));
        }
        let p = json!({"light": "infinite", "angle": 180, "elevation": 45, "ambience": 0, "gloss": -100, "texture": "red", "height": 100});
        let out = run(id, &bump, p, &ctx);
        assert!(out.get_pixel(40, 60).g > out.get_pixel(60, 60).g && out.get_pixel(60, 60).g > out.get_pixel(80, 60).g);
    }
}
