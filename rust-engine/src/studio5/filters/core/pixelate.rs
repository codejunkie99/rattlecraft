//! The filters of the menu Filter > Pixelate, and the dot screens for halftone filters.

use rayon::prelude::*;

use super::super::registry::{Alias, FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::conv::{Tap, box_blur, taps};
use super::img::{Edge, Img, Sampler, luma, rgb_f, store, surface_rows, unpremul};
use super::random::{Row, hash, unit};
use crate::rt_core::raster::Surface;

const SEED: ParamSpec = ParamSpec::int("seed", "Seed", Unit::None, 0, 999_999, 1);
const CELL: &[Alias] = &[Alias::new("cellSize", "cell")];

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.colorHalftone",
            label: "Color Halftone…",
            category: "Pixelate",
            description: "Draw each color channel with dots of different sizes, like a printed page",
            params: &[
                ParamSpec::int("radius", "Max. Radius", Unit::Pixels, 4, 127, 8),
                ParamSpec::int("angle1", "Screen Angle Channel 1", Unit::Degrees, -360, 360, 108),
                ParamSpec::int("angle2", "Screen Angle Channel 2", Unit::Degrees, -360, 360, 162),
                ParamSpec::int("angle3", "Screen Angle Channel 3", Unit::Degrees, -360, 360, 90),
            ],
            run: color_halftone,
        },
        traits: Traits { reach: |v| Reach::Pixels(3 * v.int("radius") as u32 + 3), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.crystallize",
            label: "Crystallize…",
            category: "Pixelate",
            description: "Collect pixels in polygons with one color",
            params: &[ParamSpec::int("cell", "Cell Size", Unit::Pixels, 3, 300, 14), SEED],
            run: crystallize,
        },
        traits: Traits { aliases: CELL, reach: |v| Reach::Pixels(4 * v.float("cell").ceil() as u32 + 4), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.facet",
            label: "Facet",
            category: "Pixelate",
            description: "Collect similar pixels in flat areas, like brush strokes",
            params: &[],
            run: facet,
        },
        traits: Traits { reach: |_| Reach::Pixels(2), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.fragment",
            label: "Fragment",
            category: "Pixelate",
            description: "Average four copies of the image that are 4 pixels away",
            params: &[],
            run: |s, _, ctx| {
                let list = [(-4, -4), (4, -4), (-4, 4), (4, 4)].map(|(dx, dy)| Tap { dx, dy, w: 0.25 });
                Ok(taps(ctx, &Img::premul(s), &list)?.surface())
            },
        },
        traits: Traits { reach: |_| Reach::Pixels(4), spreads: true, ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.mezzotint",
            label: "Mezzotint…",
            category: "Pixelate",
            description: "Change each channel to a random pattern of full colors",
            params: &[
                ParamSpec::choice(
                    "type",
                    "Type",
                    &[
                        "fineDots",
                        "mediumDots",
                        "grainyDots",
                        "coarseDots",
                        "shortLines",
                        "mediumLines",
                        "longLines",
                        "shortStrokes",
                        "mediumStrokes",
                        "longStrokes",
                    ],
                    0,
                ),
                SEED,
            ],
            run: mezzotint,
        },
        traits: Traits::POINT,
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.mosaic",
            label: "Mosaic…",
            category: "Pixelate",
            description: "Collect pixels in squares with one color",
            params: &[ParamSpec::int("cell", "Cell Size", Unit::Pixels, 1, 256, 12)],
            run: mosaic,
        },
        traits: Traits { aliases: CELL, reach: |v| Reach::Pixels(v.float("cell").ceil() as u32 + 1), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.pixelate.pointillize",
            label: "Pointillize…",
            category: "Pixelate",
            description: "Draw random dots on the background color",
            params: &[ParamSpec::int("cell", "Cell Size", Unit::Pixels, 3, 300, 5), SEED],
            run: pointillize,
        },
        traits: Traits { aliases: CELL, reach: |v| Reach::Pixels(4 * v.float("cell").ceil() as u32 + 4), ..Traits::DEFAULT },
    },
];

/// Averages the pixels with the same label. `label(x, y)` gives a number below `count`.
fn average_groups(ctx: &FilterContext, s: &Surface, count: usize, label: impl Fn(usize, usize) -> usize + Sync) -> Result<Surface, String> {
    let w = s.w as usize;
    let rows = (s.h as usize).div_ceil(8).max(16);
    let labels: Vec<u32> =
        (0..s.h as usize).into_par_iter().flat_map_iter(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| label(x, y) as u32).collect();
    ctx.check()?;
    // Whole numbers, so the order of the additions has no effect.
    let sums = s
        .data
        .par_chunks(w * 4 * rows)
        .zip(labels.par_chunks(w * rows))
        .map(|(px, labels)| {
            let mut sum = vec![[0u64; 5]; count];
            for (p, l) in px.chunks_exact(4).zip(labels) {
                let (t, a) = (&mut sum[*l as usize], p[3] as u64);
                for c in 0..3 {
                    t[c] += p[c] as u64 * a;
                }
                t[3] += a;
                t[4] += 1;
            }
            sum
        })
        .reduce(
            || vec![[0u64; 5]; count],
            |mut a, b| {
                a.iter_mut().zip(&b).for_each(|(a, b)| (0..5).for_each(|c| a[c] += b[c]));
                a
            },
        );
    let colors: Vec<[u8; 4]> = sums
        .iter()
        .map(|t| {
            let c = |i: usize| if t[3] > 0 { ((t[i] + t[3] / 2) / t[3]) as u8 } else { 0 };
            [c(0), c(1), c(2), if t[4] > 0 { ((t[3] + t[4] / 2) / t[4]) as u8 } else { 0 }]
        })
        .collect();
    surface_rows(ctx, w, s.h as usize, |y, row| {
        for (o, l) in row.chunks_exact_mut(4).zip(&labels[y * w..]) {
            o.copy_from_slice(&colors[*l as usize]);
        }
    })
}

fn mosaic(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let cell = v.float("cell");
    if cell <= 1.0 {
        return Ok(s.clone_surface());
    }
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let index = |p: usize, start: f32| ((p as f32 + 0.5 + start) / cell).floor() as i64;
    let (x0, y0) = (index(0, f.x), index(0, f.y));
    let (nx, ny) = (index(s.w as usize - 1, f.x) - x0 + 1, index(s.h as usize - 1, f.y) - y0 + 1);
    average_groups(ctx, s, (nx * ny) as usize, |x, y| ((index(y, f.y) - y0) * nx + index(x, f.x) - x0) as usize)
}

/// Random points: one in each square of a grid.
struct Points {
    cell: f32,
    seed: i32,
}

impl Points {
    fn at(&self, i: i32, j: i32) -> (f32, f32) {
        ((i as f32 + unit(&[self.seed, i, j, 0])) * self.cell, (j as f32 + unit(&[self.seed, i, j, 1])) * self.cell)
    }

    /// The square of the nearest point, and the square of the distance.
    fn nearest(&self, x: f32, y: f32) -> (i32, i32, f32) {
        let (ci, cj) = ((x / self.cell).floor() as i32, (y / self.cell).floor() as i32);
        let mut best = (0, 0, f32::MAX);
        // A point two squares away can be the nearest one.
        for j in cj - 2..=cj + 2 {
            for i in ci - 2..=ci + 2 {
                let (px, py) = self.at(i, j);
                let d = (px - x) * (px - x) + (py - y) * (py - y);
                if d < best.2 {
                    best = (i, j, d);
                }
            }
        }
        best
    }
}

fn crystallize(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let cell = v.float("cell").max(1.0);
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let points = Points { cell, seed: ctx.seed_for(v) as i32 };
    let index = |p: f32| (p / cell).floor() as i32;
    let (x0, y0) = (index(f.x) - 3, index(f.y) - 3);
    let nx = (index(f.x + s.w as f32) - x0 + 4) as usize;
    let ny = (index(f.y + s.h as f32) - y0 + 4) as usize;
    average_groups(ctx, s, nx * ny, |x, y| {
        let (i, j, _) = points.nearest(x as f32 + 0.5 + f.x, y as f32 + 0.5 + f.y);
        (j - y0) as usize * nx + (i - x0) as usize
    })
}

fn pointillize(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let cell = v.float("cell").max(1.0);
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let points = Points { cell, seed: ctx.seed_for(v) as i32 };
    let soft = box_blur(ctx, &Img::premul(s), cell * 0.35, cell * 0.35)?;
    let sampler = Sampler { img: &soft, edge: Edge::Repeat };
    let paper = rgb_f([ctx.background.r, ctx.background.g, ctx.background.b]);
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (px, py) = (x as f32 + 0.5 + f.x, y as f32 + 0.5 + f.y);
            let (i, j, d) = points.nearest(px, py);
            let (cx, cy) = points.at(i, j);
            // Dots of different sizes with an edge of one pixel.
            let r = cell * (0.45 + 0.25 * unit(&[points.seed, i, j, 2]));
            let k = (r - d.sqrt() + 0.5).clamp(0.0, 1.0);
            let dot = unpremul(sampler.bilinear(cx - f.x, cy - f.y));
            let a = s.data[(y * w + x) * 4 + 3];
            let c: [f32; 3] = std::array::from_fn(|c| paper[c] + (dot[c] - paper[c]) * k);
            super::img::store_rgb(c, &mut o[..3]);
            o[3] = a;
        }
    })
}

/// The filter of Kuwahara: the mean value of the 3 x 3 square with the smallest variance.
fn facet(s: &Surface, _: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let img = Img::premul(s);
    // The mean value and the variance of each 3 x 3 square, stored at its center.
    let mean = box_blur(ctx, &img, 1.0, 1.0)?;
    let square = box_blur(ctx, &img.map(|p| [p[0] * p[0] + p[1] * p[1] + p[2] * p[2] + p[3] * p[3]]), 1.0, 1.0)?;
    let w = img.w;
    surface_rows(ctx, w, img.h, |y, row| {
        let y = y as isize;
        let (up, down) = ((y - 1).max(0) as usize, (y + 1).min(img.h as isize - 1) as usize);
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let best = [(l, up), (r, up), (l, down), (r, down)]
                .map(|(i, j)| {
                    let m = mean.px[j * w + i];
                    (square.px[j * w + i][0] - m.iter().map(|v| v * v).sum::<f32>(), m)
                })
                .into_iter()
                .fold((f32::MAX, [0.0; 4]), |a, b| if b.0 < a.0 { b } else { a });
            store(best.1, o);
        }
    })
}

/// Each channel becomes 0 or 255. The limit is a random number with the same probability for
/// each value, so the mean brightness stays. The type sets the shape of equal limits.
fn mezzotint(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let kind = v.choice("type");
    let seed = ctx.seed_for(v) as i32;
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let (fx, fy) = (f.x.round() as i32, f.y.round() as i32);
    let limit = move |x: i32, y: i32, c: i32| -> u8 {
        let block = |n: i32| hash(&[seed, x.div_euclid(n), y.div_euclid(n), c, n]);
        // Lines have a random start in each row, and strokes are two pixels high.
        let run = |n: i32, high: i32| {
            let row = y.div_euclid(high);
            let shift = (hash(&[seed, row, c, 7]) % 997) as i32;
            hash(&[seed, (x + shift).div_euclid(n), row, c, n])
        };
        let bits = match kind {
            0 => block(1),
            1 => block(2),
            2 => block(if hash(&[seed, x.div_euclid(2), y.div_euclid(2), 9]) & 1 == 0 { 1 } else { 2 }),
            3 => block(3),
            4 => run(6, 1),
            5 => run(14, 1),
            6 => run(40, 1),
            7 => run(6, 2),
            8 => run(14, 2),
            _ => run(40, 2),
        };
        // 1 to 255: black stays black and white stays white.
        ((bits >> 8) % 255 + 1) as u8
    };
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        for (x, (o, p)) in row.chunks_exact_mut(4).zip(s.data[y * w * 4..].chunks_exact(4)).enumerate() {
            for c in 0..3 {
                o[c] = if p[c] >= limit(x as i32 + fx, y as i32 + fy, c as i32) { 255 } else { 0 };
            }
            o[3] = p[3];
        }
    })
}

/// A grid of round dots. The area of each dot is the value of the picture at its center.
pub struct Screen {
    pitch: f32,
    sin: f32,
    cos: f32,
    /// The radius for a value from 0 to 1, in units of the pitch.
    radius: Vec<f32>,
}

impl Screen {
    /// `pitch` is the distance between two dots.
    pub fn new(pitch: f32, angle: f32) -> Self {
        // The covered area of a square for each radius: exact for a circle inside the square,
        // and counted for a larger one.
        const N: usize = 64;
        let area = |r: f32| -> f32 {
            if r <= 0.5 {
                return std::f32::consts::PI * r * r;
            }
            let inside = (0..N * N).filter(|i| ((i % N) as f32 + 0.5).hypot((i / N) as f32 + 0.5) / N as f32 * 0.5 < r).count();
            inside as f32 / (N * N) as f32
        };
        let table: Vec<(f32, f32)> = (0..=72).map(|i| i as f32 / 100.0).map(|r| (area(r), r)).collect();
        let radius = (0..=256)
            .map(|i| {
                let v = i as f32 / 256.0;
                let k = table.iter().position(|t| t.0 >= v).unwrap_or(table.len() - 1).max(1);
                let (a, b) = (table[k - 1], table[k]);
                if b.0 > a.0 { a.1 + (b.1 - a.1) * ((v - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { b.1 }
            })
            .collect();
        let (sin, cos) = angle.to_radians().sin_cos();
        Self { pitch: pitch.max(1.0), sin, cos, radius }
    }

    /// How much a dot covers the pixel at `(x, y)`: 0 to 1. `value(x, y)` reads the picture.
    pub fn cover(&self, x: f32, y: f32, value: impl Fn(f32, f32) -> f32) -> f32 {
        let (u, v) = ((x * self.cos + y * self.sin) / self.pitch, (y * self.cos - x * self.sin) / self.pitch);
        let (i, j) = (u.floor(), v.floor());
        let mut top = 0.0f32;
        // A dot can reach into the next square.
        for dj in -1..=1 {
            for di in -1..=1 {
                let (cu, cv) = (i + di as f32 + 0.5, j + dj as f32 + 0.5);
                let d = (u - cu).hypot(v - cv);
                if d > 0.75 + 1.0 / self.pitch {
                    continue;
                }
                let (cx, cy) = ((cu * self.cos - cv * self.sin) * self.pitch, (cu * self.sin + cv * self.cos) * self.pitch);
                let val = value(cx, cy).clamp(0.0, 1.0);
                if val > 0.0 {
                    // The largest value also fills the corners between four dots.
                    let r = if val > 0.998 { 0.71 + 1.0 / self.pitch } else { self.radius[(val * 256.0 + 0.5) as usize] };
                    top = top.max(((r - d) * self.pitch + 0.5).clamp(0.0, 1.0));
                }
            }
        }
        top
    }
}

fn color_halftone(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    // A dot with the largest radius covers its square completely.
    let pitch = v.float("radius").max(1.0) * std::f32::consts::SQRT_2;
    let screens = ["angle1", "angle2", "angle3"].map(|a| Screen::new(pitch, v.float(a)));
    let soft = box_blur(ctx, &Img::premul(s), pitch * 0.4, pitch * 0.4)?;
    let sampler = Sampler { img: &soft, edge: Edge::Repeat };
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (px, py) = (x as f32 + 0.5 + f.x, y as f32 + 0.5 + f.y);
            for c in 0..3 {
                let k = screens[c].cover(px, py, |x, y| unpremul(sampler.bilinear(x - f.x, y - f.y))[c]);
                o[c] = (k * 255.0 + 0.5) as u8;
            }
            o[3] = s.data[(y * w + x) * 4 + 3];
        }
    })
}

/// Black dots on white, with a size that follows the darkness of the picture.
pub fn halftone(s: &Surface, ctx: &FilterContext, pitch: f32, angle: f32) -> Result<Surface, String> {
    let screen = Screen::new(pitch, angle);
    let soft = box_blur(ctx, &Img::premul(s), pitch * 0.4, pitch * 0.4)?;
    let sampler = Sampler { img: &soft, edge: Edge::Repeat };
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let k = screen.cover(x as f32 + 0.5 + f.x, y as f32 + 0.5 + f.y, |x, y| {
                let c = unpremul(sampler.bilinear(x - f.x, y - f.y));
                1.0 - luma(c[0], c[1], c[2])
            });
            let v = ((1.0 - k) * 255.0 + 0.5) as u8;
            o.copy_from_slice(&[v, v, v, s.data[(y * w + x) * 4 + 3]]);
        }
    })
}

/// A random number for a pixel, for filters that move single pixels.
pub fn pick(row: Row, x: i32, n: u32) -> i32 {
    ((row.bits(x) >> 8) % n) as i32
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

    fn gray(v: u8) -> Surface {
        Surface::new(480, 480, Rgba8::new(v, v, v, 255))
    }

    fn mean(s: &Surface) -> f64 {
        s.data.chunks(4).map(|p| p[0] as f64).sum::<f64>() / (s.w * s.h) as f64
    }

    #[test]
    fn mosaic_averages_each_square() {
        let mut s = Surface::blank(10, 4);
        for y in 0..4 {
            for x in 0..10 {
                s.set_pixel(x, y, Rgba8::new(x as u8 * 10, 0, 0, 255));
            }
        }
        let out = run("filter.pixelate.mosaic", &s, json!({"cellSize": 4}));
        assert_eq!([0, 3, 4, 7, 8, 9].map(|x| out.get_pixel(x, 2).r), [15, 15, 55, 55, 85, 85]);
        assert_eq!(run("filter.pixelate.mosaic", &s, json!({"cell": 1})).data, s.data);
    }

    #[test]
    fn dots_and_random_patterns_keep_the_mean_brightness() {
        for v in [40u8, 128, 210] {
            for kind in ["fineDots", "grainyDots", "coarseDots", "mediumLines", "longStrokes"] {
                let m = mean(&run("filter.pixelate.mezzotint", &gray(v), json!({"type": kind})));
                assert!((m - v as f64).abs() < 14.0, "{kind} {v}: {m}");
            }
            let m = mean(&run("filter.pixelate.colorHalftone", &gray(v), json!({})));
            assert!((m - v as f64).abs() < 6.0, "color halftone {v}: {m}");
            let m = mean(&run("filter.stylize.halftone", &gray(v), json!({})));
            assert!((m - v as f64).abs() < 6.0, "halftone {v}: {m}");
        }
        for v in [0, 255] {
            assert_eq!(mean(&run("filter.pixelate.mezzotint", &gray(v), json!({}))), v as f64);
            assert_eq!(mean(&run("filter.pixelate.colorHalftone", &gray(v), json!({}))), v as f64);
        }
    }

    #[test]
    fn crystals_have_flat_colors_and_about_the_right_size() {
        let mut s = Surface::blank(120, 120);
        for y in 0..120 {
            for x in 0..120 {
                s.set_pixel(x, y, Rgba8::new(x as u8 * 2, y as u8 * 2, 90, 255));
            }
        }
        let out = run("filter.pixelate.crystallize", &s, json!({"cell": 12}));
        let colors: std::collections::HashSet<&[u8]> = out.data.chunks(4).collect();
        assert!((70..=140).contains(&colors.len()), "{} cells for 100 squares", colors.len());
        assert!((mean(&out) - mean(&s)).abs() < 1.0);
        assert_eq!(run("filter.pixelate.facet", &gray(77), json!({})).data, gray(77).data);
    }

    #[test]
    fn a_fragment_is_four_faint_copies() {
        let mut s = Surface::new(30, 30, Rgba8::black());
        s.set_pixel(15, 15, Rgba8::white());
        let out = run("filter.pixelate.fragment", &s, json!({}));
        for (x, y, v) in [(11, 11, 64), (19, 11, 64), (11, 19, 64), (19, 19, 64), (15, 15, 0)] {
            assert_eq!(out.get_pixel(x, y).r, v);
        }
    }
}
