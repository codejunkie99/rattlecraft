//! Filters that add or correct the errors of a camera lens.

use super::super::registry::{Alias, FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::img::{Edge, Img, Sampler, load, map_color, smoothstep, store, surface_rows, unpremul};
use crate::rt_core::raster::Surface;

const AREAS: &[&str] = &["transparent", "repeatEdge", "black"];

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.lens.lensCorrection",
            label: "Lens Correction…",
            category: "Lens",
            description: "Correct distortion, color fringes, dark corners and perspective",
            params: &[
                ParamSpec::float("removeDistortion", "Remove Distortion", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("fixRedCyan", "Fix Red/Cyan Fringe", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("fixGreenMagenta", "Fix Green/Magenta Fringe", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("fixBlueYellow", "Fix Blue/Yellow Fringe", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("vignetteAmount", "Vignette Amount", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("vignetteMidpoint", "Vignette Midpoint", Unit::None, 0.0, 100.0, 50.0),
                ParamSpec::float("verticalPerspective", "Vertical Perspective", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("horizontalPerspective", "Horizontal Perspective", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("scale", "Scale", Unit::Percent, 50.0, 150.0, 100.0),
                ParamSpec::choice("edge", "Edge", AREAS, 0),
            ],
            run: lens_correction,
        },
        traits: Traits::DEFAULT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.lens.chromaticAberration",
            label: "Chromatic Aberration…",
            category: "Lens",
            description: "Move the red channel outward and the blue channel inward",
            params: &[
                ParamSpec::float("strength", "Strength", Unit::Pixels, -100.0, 100.0, 5.0),
                ParamSpec::float("centerX", "Center X", Unit::Percent, 0.0, 100.0, 50.0),
                ParamSpec::float("centerY", "Center Y", Unit::Percent, 0.0, 100.0, 50.0),
            ],
            run: chromatic_aberration,
        },
        traits: Traits { reach: |v| Reach::Pixels(v.float("strength").abs().ceil() as u32 * 2 + 2), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.lens.vignette",
            label: "Vignette…",
            category: "Lens",
            description: "Make the corners darker or lighter",
            params: &[
                ParamSpec::float("amount", "Amount", Unit::None, -100.0, 100.0, -55.0),
                ParamSpec::float("midpoint", "Midpoint", Unit::None, 0.0, 100.0, 50.0),
                ParamSpec::float("roundness", "Roundness", Unit::None, -100.0, 100.0, 0.0),
                ParamSpec::float("feather", "Feather", Unit::None, 0.0, 100.0, 80.0),
            ],
            run: vignette,
        },
        // The old parameter "strength" made the corners darker with a positive value.
        traits: Traits { aliases: &[Alias { old: "strength", new: "amount", factor: -1.0 }], ..Traits::POINT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.distort.lensDistortion",
            label: "Lens Distortion…",
            category: "Distort",
            description: "Bend straight lines like a wide-angle lens (barrel) or a long lens (pincushion)",
            params: &[
                ParamSpec::float("amount", "Amount", Unit::None, -100.0, 100.0, 30.0),
                ParamSpec::float("zoom", "Zoom", Unit::Percent, 50.0, 200.0, 100.0),
                ParamSpec::choice("undefinedAreas", "Undefined Areas", AREAS, 0),
            ],
            run: |s, v, ctx| {
                let g = Geometry { distortion: bend(v.float("amount")), scale: v.float("zoom") / 100.0, ..Geometry::new(s, ctx) };
                g.apply(s, ctx, v.choice("undefinedAreas"), [0.0; 3], &|c, _| c)
            },
        },
        traits: Traits::DEFAULT,
    },
];

/// The change of the radius at the corner for an amount from -100 to 100.
fn bend(amount: f32) -> f32 {
    amount / 100.0 * 0.4
}

/// The darkness at a distance from the center. `t` is 0 at the center and 1 at a corner.
fn falloff(t: f32, midpoint: f32, feather: f32) -> f32 {
    let (m, f) = (midpoint / 100.0, feather / 100.0);
    smoothstep(m * (1.0 - f), (m + (1.0 - m) * f).max(m * (1.0 - f) + 0.004), t)
}

#[inline(always)]
fn shade(c: [f32; 3], amount: f32, t: f32) -> [f32; 3] {
    let k = amount / 100.0 * t;
    c.map(|v| if k < 0.0 { v * (1.0 + k) } else { v + (1.0 - v) * k })
}

fn vignette(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let (amount, midpoint, feather) = (v.float("amount"), v.float("midpoint"), v.float("feather"));
    let round = v.float("roundness") / 100.0;
    let (cx, cy) = (f.w / 2.0, f.h / 2.0);
    let long = cx.max(cy);
    // A positive roundness goes from the shape of the picture to a circle. A negative one goes
    // to a rectangle with round corners.
    let (rx, ry) = (cx + (long - cx) * round.max(0.0), cy + (long - cy) * round.max(0.0));
    let power = 2.0 + 6.0 * (-round).max(0.0);
    let size = |x: f32, y: f32| {
        let (x, y) = ((x / rx).abs(), (y / ry).abs());
        if power == 2.0 { x.hypot(y) } else { (x.powf(power) + y.powf(power)).powf(1.0 / power) }
    };
    let corner = size(cx, cy).max(1e-6);
    map_color(ctx, s, |c, x, y| {
        let t = size(x as f32 + 0.5 + f.x - cx, y as f32 + 0.5 + f.y - cy) / corner;
        shade(c, amount, falloff(t, midpoint, feather))
    })
}

fn chromatic_aberration(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let shift = v.float("strength");
    if shift == 0.0 {
        return Ok(s.clone_surface());
    }
    let img = Img::premul(s);
    let f = ctx.frame_for(img.w, img.h);
    let (cx, cy) = (f.w * v.float("centerX") / 100.0 - f.x, f.h * v.float("centerY") / 100.0 - f.y);
    // The shift is complete at the distance of half the diagonal and is smaller inside.
    let k = shift / (f.w.hypot(f.h) / 2.0).max(1.0);
    let sampler = Sampler { img: &img, edge: Edge::Repeat };
    let w = img.w;
    surface_rows(ctx, w, img.h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let p = &s.data[(y * w + x) * 4..][..4];
            o.copy_from_slice(p);
            if p[3] == 0 {
                continue;
            }
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = ((px - cx) * k, (py - cy) * k);
            for (c, side) in [(0, -1.0f32), (2, 1.0)] {
                let q = sampler.bilinear(px + dx * side, py + dy * side);
                // A transparent place has no color to give.
                if q[3] > 0.004 {
                    o[c] = super::img::byte(unpremul(q)[c]);
                }
            }
        }
    })
}

/// Where a pixel of the result comes from.
struct Geometry {
    cx: f32,
    cy: f32,
    /// Half the diagonal.
    size: f32,
    /// The factor of the radius is `1 + distortion * r^2`.
    distortion: f32,
    vertical: f32,
    horizontal: f32,
    sin: f32,
    cos: f32,
    scale: f32,
}

impl Geometry {
    fn new(s: &Surface, ctx: &FilterContext) -> Self {
        let f = ctx.frame_for(s.w as usize, s.h as usize);
        let size = (f.w.hypot(f.h) / 2.0).max(1.0);
        Self {
            cx: f.w / 2.0 - f.x,
            cy: f.h / 2.0 - f.y,
            size,
            distortion: 0.0,
            vertical: 0.0,
            horizontal: 0.0,
            sin: 0.0,
            cos: 1.0,
            scale: 1.0,
        }
    }

    /// The place in units of [`Geometry::size`], before the distortion.
    #[inline(always)]
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = ((x - self.cx) / (self.size * self.scale), (y - self.cy) / (self.size * self.scale));
        let (x, y) = (x * self.cos - y * self.sin, x * self.sin + y * self.cos);
        let d = (1.0 + self.horizontal * x + self.vertical * y).max(0.05);
        (x / d, y / d)
    }

    /// `finish(color, r)` changes the color. `r` is the distance in the source: 1 at a corner.
    fn apply(
        &self,
        s: &Surface,
        ctx: &FilterContext,
        area: usize,
        fringe: [f32; 3],
        finish: &(dyn Fn([f32; 3], f32) -> [f32; 3] + Sync),
    ) -> Result<Surface, String> {
        let img = Img::premul(s);
        let edge = if area == 1 { Edge::Repeat } else { Edge::Transparent };
        let sampler = Sampler { img: &img, edge };
        let (w, h) = (img.w as f32, img.h as f32);
        surface_rows(ctx, img.w, img.h, |y, row| {
            for (x, o) in row.chunks_exact_mut(4).enumerate() {
                let (px, py) = self.place(x as f32 + 0.5, y as f32 + 0.5);
                let r2 = px * px + py * py;
                let read = |extra: f32| {
                    let k = (1.0 + self.distortion * r2 + extra) * self.size;
                    let (sx, sy) = (self.cx + px * k, self.cy + py * k);
                    let q = sampler.cubic(sx, sy);
                    if area == 2 && !(0.0..=w).contains(&sx) | !(0.0..=h).contains(&sy) { [0.0, 0.0, 0.0, 1.0] } else { q }
                };
                let mut q = read(fringe[1]);
                for c in [0, 2] {
                    if fringe[c] != fringe[1] {
                        let t = read(fringe[c]);
                        // Both colors use the alpha of the green channel.
                        q[c] = if t[3] > 0.004 { t[c] / t[3] * q[3] } else { q[c] };
                    }
                }
                let c = finish(unpremul(q), r2.sqrt());
                store([c[0] * q[3], c[1] * q[3], c[2] * q[3], q[3]], o);
            }
        })
    }
}

fn lens_correction(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (sin, cos) = v.float("angle").to_radians().sin_cos();
    let g = Geometry {
        distortion: -bend(v.float("removeDistortion")),
        vertical: v.float("verticalPerspective") / 100.0 * 0.5,
        horizontal: v.float("horizontalPerspective") / 100.0 * 0.5,
        sin,
        cos,
        scale: v.float("scale") / 100.0,
        ..Geometry::new(s, ctx)
    };
    // 100 moves a channel by 1 % of the distance to the center.
    let fringe = ["fixRedCyan", "fixGreenMagenta", "fixBlueYellow"].map(|k| v.float(k) / 10_000.0);
    let (amount, midpoint) = (v.float("vignetteAmount"), v.float("vignetteMidpoint"));
    let still = g.distortion == 0.0 && g.vertical == 0.0 && g.horizontal == 0.0 && sin == 0.0 && cos == 1.0 && g.scale == 1.0;
    if still && fringe == [0.0; 3] {
        if amount == 0.0 {
            return Ok(s.clone_surface());
        }
        let w = s.w as usize;
        return surface_rows(ctx, w, s.h as usize, |y, row| {
            for (x, o) in row.chunks_exact_mut(4).enumerate() {
                let p = load(&s.data[(y * w + x) * 4..][..4]);
                let r = (x as f32 + 0.5 - g.cx).hypot(y as f32 + 0.5 - g.cy) / g.size;
                let c = shade(unpremul(p), amount, falloff(r, midpoint, 80.0));
                store([c[0] * p[3], c[1] * p[3], c[2] * p[3], p[3]], o);
            }
        });
    }
    g.apply(s, ctx, v.choice("edge"), fringe, &|c, r| if amount == 0.0 { c } else { shade(c, amount, falloff(r, midpoint, 80.0)) })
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

    /// White dots on black. Returns the place of the brightest pixel in a part of the image.
    fn dots(points: &[(i32, i32)]) -> Surface {
        let mut s = Surface::new(101, 101, Rgba8::black());
        for &(x, y) in points {
            for (i, j) in (-2..=2).flat_map(|j| (-2..=2).map(move |i| (i, j))) {
                s.set_pixel((x + i) as u32, (y + j) as u32, Rgba8::white());
            }
        }
        s
    }

    fn center(s: &Surface, channel: usize, x0: usize) -> (f64, f64) {
        let (mut n, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for (i, p) in s.data.chunks(4).enumerate().filter(|(i, _)| i % 101 >= x0) {
            let v = p[channel] as f64;
            n += v;
            sx += v * (i % 101) as f64;
            sy += v * (i / 101) as f64;
        }
        (sx / n, sy / n)
    }

    #[test]
    fn the_vignette_changes_the_corners_and_not_the_center() {
        let s = Surface::new(120, 80, Rgba8::new(200, 100, 50, 255));
        let old = run("filter.lens.vignette", &s, json!({"strength": 38}));
        assert_eq!(old.data, run("filter.lens.vignette", &s, json!({"amount": -38})).data);
        assert_eq!(old.get_pixel(60, 40), s.get_pixel(60, 40));
        let corner = old.get_pixel(0, 0);
        assert!((corner.r as f32 - 200.0 * 0.62).abs() < 3.0 && corner.a == 255, "{corner:?}");
        let light = run("filter.lens.vignette", &s, json!({"amount": 100, "feather": 0, "midpoint": 90, "roundness": -100}));
        assert!(light.get_pixel(0, 0).b > 250 && light.get_pixel(60, 2).b == 50);
        assert_eq!(run("filter.lens.vignette", &s, json!({"amount": 0})).data, s.data);
    }

    #[test]
    fn chromatic_aberration_moves_red_outward_and_blue_inward() {
        let s = dots(&[(85, 50)]);
        let out = run("filter.lens.chromaticAberration", &s, json!({"strength": 6}));
        let (r, g, b) = (center(&out, 0, 60).0, center(&out, 1, 60).0, center(&out, 2, 60).0);
        // The dot is 35 pixels from the center, and 6 pixels is the shift at half the diagonal.
        let k = 6.0 / (101f64.hypot(101.0) / 2.0);
        let (red, blue) = (35.0 / (1.0 - k) - 35.0, 35.0 - 35.0 / (1.0 + k));
        assert!((g - 85.0).abs() < 0.01 && (r - g - red).abs() < 0.15 && (g - b - blue).abs() < 0.15, "{r} {g} {b}");
        assert_eq!(run("filter.lens.chromaticAberration", &s, json!({"strength": 0})).data, s.data);
    }

    #[test]
    fn lens_correction_is_neutral_by_default_and_corrects_a_distortion() {
        let s = dots(&[(80, 50)]);
        assert_eq!(run("filter.lens.lensCorrection", &s, json!({})).data, s.data);
        let barrel = run("filter.distort.lensDistortion", &s, json!({"amount": 100}));
        let moved = center(&barrel, 1, 0).0;
        assert!(moved < 79.0, "a barrel distortion moves the dot to the center: {moved}");
        let back = run("filter.lens.lensCorrection", &barrel, json!({"removeDistortion": 100}));
        assert!((center(&back, 1, 0).0 - 80.0).abs() < 0.6, "{}", center(&back, 1, 0).0);
        let turned = run("filter.lens.lensCorrection", &s, json!({"angle": 90}));
        let (x, y) = center(&turned, 1, 0);
        assert!((x - 50.0).abs() < 0.1 && ((y - 50.0).abs() - 30.0).abs() < 0.1, "{x} {y}");
        let red = run("filter.lens.lensCorrection", &s, json!({"fixRedCyan": 100}));
        assert!(center(&red, 0, 0).0 < center(&red, 1, 0).0);
    }

    #[test]
    fn perspective_and_scale_change_the_size() {
        let s = dots(&[(80, 20), (80, 80)]);
        let small = run("filter.lens.lensCorrection", &s, json!({"scale": 50}));
        assert!((center(&small, 1, 0).0 - 65.0).abs() < 0.3);
        let tilt = run("filter.lens.lensCorrection", &s, json!({"verticalPerspective": 60, "edge": "repeatEdge"}));
        assert!(tilt.data != s.data && tilt.data.chunks(4).all(|p| p[3] == 255));
    }
}
