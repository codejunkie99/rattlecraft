//! Paints an image with single brush strokes.
//!
//! The method follows Hertzmann (1998): each layer has a brush size and paints only where the
//! canvas still differs from the image. A stroke takes its color from the image and its
//! direction from the flow of the edges. The canvas also has a paint height for the light.

use rayon::prelude::*;

use super::buf::{Img, Plane, blur, smoothstep};
use super::flow::Flow;
use super::noise::{hash, rnd, value};

/// The shape of the paint mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    /// Parallel hairs. The paint gets thin at the end of the stroke.
    Bristle,
    /// A round dab.
    Round,
    /// A flat knife: straight sides, constant color, a ridge of paint at one side.
    Knife,
}

#[derive(Clone, Copy, Debug)]
struct Stroke {
    x: f32,
    y: f32,
    dir: (f32, f32),
    half_len: f32,
    half_wid: f32,
    color: [f32; 3],
    variant: u32,
}

const VARIANTS: usize = 8;
const COLS: usize = 96;
const ROWS: usize = 40;

/// The paint mark as a table of opacity and height, in several variants and two sizes.
struct Marks {
    /// Each entry: columns, rows, cells of all variants.
    levels: Vec<(usize, usize, Vec<[f32; 2]>)>,
}

impl Marks {
    fn new(tip: Tip, seed: u32) -> Self {
        let mut cells = Vec::with_capacity(COLS * ROWS * VARIANTS);
        for n in 0..VARIANTS {
            let s = seed ^ (n as u32 * 7919);
            for j in 0..ROWS {
                for i in 0..COLS {
                    let u = (i as f32 + 0.5) / COLS as f32 * 2.0 - 1.0;
                    let v = (j as f32 + 0.5) / ROWS as f32 * 2.0 - 1.0;
                    // An empty frame keeps the outline of the stroke smooth.
                    let frame = i == 0 || j == 0 || i == COLS - 1 || j == ROWS - 1;
                    cells.push(if frame { [0.0, 0.0] } else { mark(tip, u, v, j, s) });
                }
            }
        }
        let mut levels = vec![(COLS, ROWS, cells)];
        for _ in 0..3 {
            let (c, r, from) = levels.last().map(|l| (l.0, l.1, &l.2)).unwrap_or((2, 2, &levels[0].2));
            let (nc, nr) = (c / 2, r / 2);
            let mut to = Vec::with_capacity(nc * nr * VARIANTS);
            for n in 0..VARIANTS {
                let base = n * c * r;
                for j in 0..nr {
                    for i in 0..nc {
                        let at = |a: usize, b: usize| from[base + (2 * j + b) * c + 2 * i + a];
                        let (p, q, s, t) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                        to.push([(p[0] + q[0] + s[0] + t[0]) * 0.25, (p[1] + q[1] + s[1] + t[1]) * 0.25]);
                    }
                }
            }
            levels.push((nc, nr, to));
        }
        Marks { levels }
    }
}

/// Opacity and height of a paint mark. `u` runs along the stroke and `v` across it.
fn mark(tip: Tip, u: f32, v: f32, row: usize, seed: u32) -> [f32; 2] {
    match tip {
        Tip::Bristle => {
            // Each hair has its own load of paint and its own length.
            let load = 0.6 * rnd(row as i32, 0, seed) + 0.4 * value(row as f32 * 0.35, 3.0, seed);
            let (from, to) = (-0.98 + 0.22 * rnd(row as i32, 1, seed), 0.62 + 0.36 * rnd(row as i32, 2, seed));
            let along = smoothstep(from - 0.02, from + 0.10, u) * (1.0 - smoothstep(to - 0.16, to + 0.02, u));
            let side = 1.0 - smoothstep(0.74, 0.98, v.abs());
            // The brush gets dry: the hairs with little paint stop first.
            let dry = smoothstep(-0.2, 1.0, u) * 0.75;
            let gap = smoothstep(dry - 0.25, dry + 0.05, load * 0.8 + 0.2 * value(u * 9.0, row as f32 * 0.6, seed ^ 5));
            let a = along * side * (0.35 + 0.65 * gap);
            let rim = smoothstep(0.55, 0.85, v.abs()) * 0.35;
            [a, a * (0.35 + 0.5 * load + rim)]
        }
        Tip::Round => {
            let angle = v.atan2(u);
            let wobble = 0.86 + 0.13 * value(angle * 1.6 + 6.0, 0.5, seed);
            let r = (u * u + v * v).sqrt() / wobble;
            let a = 1.0 - smoothstep(0.80, 1.0, r);
            let streak = 0.12 * (value(u * 2.0, v * 7.0, seed ^ 3) - 0.5);
            [a, a * (0.55 + 0.35 * smoothstep(0.35, 0.85, r) + streak)]
        }
        Tip::Knife => {
            // The two ends are slightly slanted and rough, the long sides are straight.
            let slant = 0.10 * (rnd(1, 1, seed) - 0.5);
            let end = 0.90 + slant * v + 0.09 * (value(v * 5.0, 1.0, seed) - 0.5);
            let start = -0.92 - slant * v + 0.05 * (value(v * 6.0, 2.0, seed) - 0.5);
            let side = 0.90 + 0.05 * (value(u * 3.0, 4.0, seed) - 0.5);
            let a = (1.0 - smoothstep(end - 0.05, end + 0.02, u))
                * smoothstep(start - 0.02, start + 0.05, u)
                * (1.0 - smoothstep(side - 0.06, side + 0.02, v.abs()));
            let ridge = smoothstep(0.55, 0.88, v) * 0.55 + smoothstep(0.6, 0.9, u) * 0.35;
            let scratch = 0.16 * value(u * 1.2, v * 14.0, seed ^ 9);
            [a, a * (0.30 + ridge + scratch)]
        }
    }
}

/// One layer of strokes.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub tip: Tip,
    /// Size of a stroke in pixels.
    pub length: f32,
    pub width: f32,
    /// Distance between the strokes as a part of the stroke width.
    pub spacing: f32,
    /// Random change of the direction in radians.
    pub turn: f32,
    /// Random change of the brightness of each stroke.
    pub vary: f32,
    /// Paint only where the canvas differs from the image by this amount. 0 paints everywhere.
    pub threshold: f32,
    pub opacity: f32,
}

/// A painting: the colors and the height of the paint.
pub struct Canvas {
    pub img: Img,
    pub height: Plane,
}

impl Canvas {
    pub fn new(ground: Img) -> Self {
        let height = Plane { w: ground.w, h: ground.h, v: vec![0.0; ground.v.len()] };
        Canvas { img: ground, height }
    }

    /// Paints one layer. `image` is the target.
    pub fn paint(&mut self, image: &Img, flow: &Flow, l: &Layer, seed: u32) {
        let (w, h) = (image.w, image.h);
        let width = l.width.max(1.2);
        let length = l.length.max(width);
        // One color for the complete stroke: the mean of the area below it.
        let reference = blur(image, width * 0.3);
        let step = (width * l.spacing).max(1.5);
        let places = scatter(w, h, step, seed);
        let canvas = &self.img;
        let strokes: Vec<Stroke> = places
            .par_iter()
            .filter_map(|&(x, y, bits)| {
                let c = reference.sample(x, y);
                if l.threshold > 0.0 {
                    let old = canvas.sample(x, y);
                    let d = (c[0] - old[0]).abs() + (c[1] - old[1]).abs() + (c[2] - old[2]).abs();
                    if d < l.threshold {
                        return None;
                    }
                }
                let r = |s: u32| rnd(bits as i32, s as i32, seed);
                let f = flow.at(x.round() as i32, y.round() as i32);
                let (s, k) = ((r(1) - 0.5) * 2.0 * l.turn).sin_cos();
                let dir = (f[0] * k - f[1] * s, f[0] * s + f[1] * k);
                let size = 0.8 + 0.4 * r(2);
                let tone = (r(3) - 0.5) * 2.0 * l.vary;
                Some(Stroke {
                    x,
                    y,
                    // A flow line has no arrow. Half of the strokes go the other way.
                    dir: if bits & 1 == 0 { dir } else { (-dir.0, -dir.1) },
                    half_len: length * 0.5 * size,
                    half_wid: width * 0.5 * (0.85 + 0.3 * r(4)),
                    color: [c[0] + tone, c[1] + tone, c[2] + tone],
                    variant: (bits >> 8) % VARIANTS as u32,
                })
            })
            .collect();
        self.draw(&strokes, &Marks::new(l.tip, seed), l.opacity);
    }

    /// Draws the strokes in their order. Each band of rows draws its part of all strokes, so
    /// the result does not depend on the threads.
    fn draw(&mut self, strokes: &[Stroke], marks: &Marks, opacity: f32) {
        const BAND: usize = 40;
        let (w, h) = (self.img.w, self.img.h);
        let mut bands: Vec<Vec<u32>> = vec![Vec::new(); h.div_ceil(BAND)];
        for (i, s) in strokes.iter().enumerate() {
            let reach = s.dir.1.abs() * s.half_len + s.dir.0.abs() * s.half_wid + 1.0;
            if s.y + reach < 0.0 || s.y - reach > h as f32 {
                continue;
            }
            let first = (s.y - reach).max(0.0) as usize / BAND;
            let last = ((s.y + reach) as usize).min(h - 1) / BAND;
            for band in &mut bands[first.min(last)..=last] {
                band.push(i as u32);
            }
        }
        let rows = self.img.v.par_chunks_mut(w * BAND).zip(self.height.v.par_chunks_mut(w * BAND));
        rows.zip(bands.par_iter()).enumerate().for_each(|(n, ((colors, heights), list))| {
            for i in list {
                draw_stroke(colors, heights, w, n * BAND, &strokes[*i as usize], marks, opacity);
            }
        });
    }
}

fn draw_stroke(colors: &mut [[f32; 4]], heights: &mut [f32], w: usize, y0: usize, s: &Stroke, marks: &Marks, opacity: f32) {
    let (cx, cy) = s.dir;
    // Use the table with about one cell for each pixel.
    let cells = COLS as f32 / (2.0 * s.half_len);
    let level = if cells > 5.0 {
        3
    } else if cells > 2.6 {
        2
    } else if cells > 1.4 {
        1
    } else {
        0
    };
    let (cols, rows, table) = &marks.levels[level];
    let table = &table[s.variant as usize * cols * rows..(s.variant as usize + 1) * cols * rows];
    let count = colors.len() / w;
    let reach = cy.abs() * s.half_len + cx.abs() * s.half_wid;
    let top = ((s.y - reach).ceil().max(y0 as f32)) as usize;
    let bottom = ((s.y + reach).floor() as i64).min((y0 + count) as i64 - 1);
    let (ku, kv) = (*cols as f32 / (2.0 * s.half_len), *rows as f32 / (2.0 * s.half_wid));
    for y in top as i64..=bottom {
        let dy = y as f32 - s.y;
        // The part of the row inside the rectangle: two conditions on the distance to the
        // center line and to the middle of the stroke.
        let (mut lo, mut hi) = (-1e9f32, 1e9f32);
        for (k, m, limit) in [(cx, dy * cy, s.half_len), (-cy, dy * cx, s.half_wid)] {
            if k.abs() < 1e-6 {
                if m.abs() > limit {
                    hi = -1e9;
                }
            } else {
                let (a, b) = ((-limit - m) / k, (limit - m) / k);
                lo = lo.max(a.min(b));
                hi = hi.min(a.max(b));
            }
        }
        let from = (s.x + lo).ceil().max(0.0);
        let to = (s.x + hi).floor().min(w as f32 - 1.0);
        if !(from <= to) {
            continue;
        }
        let row = (y as usize - y0) * w;
        for x in from as usize..=to as usize {
            let dx = x as f32 - s.x;
            let u = ((dx * cx + dy * cy + s.half_len) * ku - 0.5).max(0.0);
            let v = ((dy * cx - dx * cy + s.half_wid) * kv - 0.5).max(0.0);
            let (i, j) = ((u as usize).min(cols - 2), (v as usize).min(rows - 2));
            let (fu, fv) = ((u - i as f32).min(1.0), (v - j as f32).min(1.0));
            let at = j * cols + i;
            let (p, q, r, t) = (table[at], table[at + 1], table[at + cols], table[at + cols + 1]);
            let bi = |n: usize| (p[n] * (1.0 - fu) + q[n] * fu) * (1.0 - fv) + (r[n] * (1.0 - fu) + t[n] * fu) * fv;
            let a = bi(0) * opacity;
            if a <= 0.002 {
                continue;
            }
            let c = &mut colors[row + x];
            for k in 0..3 {
                c[k] += (s.color[k] - c[k]) * a;
            }
            let z = &mut heights[row + x];
            *z += (bi(1) / bi(0).max(1e-3) - *z) * a;
        }
    }
}

/// One random position in each square of a grid, in a random but fixed order. Each entry also
/// has its own random bits.
fn scatter(w: usize, h: usize, step: f32, seed: u32) -> Vec<(f32, f32, u32)> {
    const PHASES: usize = 64;
    let (nx, ny) = ((w as f32 / step).ceil() as i32 + 2, (h as f32 / step).ceil() as i32 + 2);
    let mut starts = [0usize; PHASES + 1];
    let bits = |x: i32, y: i32| hash(x, y, seed ^ 0x7E57);
    for y in 0..ny {
        for x in 0..nx {
            starts[(bits(x, y) >> 26) as usize + 1] += 1;
        }
    }
    for i in 0..PHASES {
        starts[i + 1] += starts[i];
    }
    let mut out = vec![(0.0, 0.0, 0); (nx * ny) as usize];
    for y in 0..ny {
        for x in 0..nx {
            let b = bits(x, y);
            let slot = &mut starts[(b >> 26) as usize];
            let px = (x as f32 - 1.0 + rnd(x, y, seed ^ 0x11)) * step;
            let py = (y as f32 - 1.0 + rnd(x, y, seed ^ 0x22)) * step;
            out[*slot] = (px, py, b);
            *slot += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::filters::gallery::flow::flow_of;

    fn layer(tip: Tip) -> Layer {
        Layer { tip, length: 18.0, width: 8.0, spacing: 0.5, turn: 0.2, vary: 0.0, threshold: 0.0, opacity: 1.0 }
    }

    #[test]
    fn a_dense_layer_covers_the_canvas_with_the_image_colors() {
        let img = Img::from_fn(120, 90, |x, _| if x < 60 { [0.9, 0.2, 0.1, 1.0] } else { [0.1, 0.3, 0.8, 1.0] });
        let flow = flow_of(&img, 3.0, (0.7, 0.7));
        for tip in [Tip::Bristle, Tip::Round, Tip::Knife] {
            let mut c = Canvas::new(Img { w: 120, h: 90, v: vec![[0.0, 1.0, 0.0, 1.0]; 120 * 90] });
            for i in 0..3 {
                c.paint(&img, &flow, &layer(tip), 5 + i);
            }
            let near = |x: usize, c0: [f32; 4]| (5..85).filter(|y| (0..3).all(|i| (c.img.get(x, *y)[i] - c0[i]).abs() < 0.12)).count();
            assert!(near(20, [0.9, 0.2, 0.1, 1.0]) > 74 && near(100, [0.1, 0.3, 0.8, 1.0]) > 74, "{tip:?}");
            assert!(c.height.v.iter().all(|z| (0.0..=1.6).contains(z)));
        }
    }

    #[test]
    fn a_threshold_leaves_the_correct_areas_alone() {
        let img = Img { w: 64, h: 48, v: vec![[0.5, 0.5, 0.5, 1.0]; 64 * 48] };
        let flow = flow_of(&img, 2.0, (1.0, 0.0));
        let mut c = Canvas::new(img.clone());
        c.paint(&img, &flow, &Layer { threshold: 0.1, ..layer(Tip::Knife) }, 1);
        assert_eq!(c.img, img);
        assert!(c.height.v.iter().all(|z| *z == 0.0));
    }

    #[test]
    fn the_scatter_uses_each_grid_square_one_time() {
        let all = scatter(50, 30, 4.0, 9);
        let mut seen = std::collections::HashSet::new();
        for (x, y, _) in &all {
            assert!(seen.insert(((x / 4.0).floor() as i32, (y / 4.0).floor() as i32)));
        }
        assert_eq!(all.len(), 15 * 10);
    }
}
