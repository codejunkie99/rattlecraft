//! Draws the training images.
//!
//! Most images follow the "dead leaves" model: many shapes of all sizes cover each other. Such
//! images have the same statistics of edges and scales as photos. Other images look like
//! landscapes, screens with text, or plain textures. One part of the pool comes from the left
//! half of the example image of this repository.

use std::sync::Arc;

use fontdue::Font;

use crate::rng::{Rng, mix};

pub type Color = [f32; 3];

/// An RGB image with sRGB values from 0 to 1.
#[derive(Clone)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Color>,
}

impl Image {
    pub fn new(w: usize, h: usize, c: Color) -> Self {
        Self { w, h, px: vec![c; w * h] }
    }

    pub fn from_png(bytes: &[u8]) -> Self {
        let img = image::load_from_memory(bytes).expect("a readable image").to_rgb8();
        let px = img.pixels().map(|p| p.0.map(|v| v as f32 / 255.0)).collect();
        Self { w: img.width() as usize, h: img.height() as usize, px }
    }

    pub fn save(&self, path: &std::path::Path) {
        let data = self.px.iter().flatten().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect();
        image::RgbImage::from_raw(self.w as u32, self.h as u32, data).unwrap().save(path).unwrap();
    }

    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Self {
        let px = (0..h).flat_map(|r| self.px[(y + r) * self.w + x..][..w].iter().copied()).collect();
        Self { w, h, px }
    }

    /// Changes the values to the steps of an 8-bit image.
    pub fn quantize(mut self) -> Self {
        for v in self.px.iter_mut().flatten() {
            *v = (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        }
        self
    }

    fn at(&self, x: f32, y: f32) -> Color {
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = (x - fx, y - fy);
        let px = |x: f32, y: f32| {
            let cx = (x.max(0.0) as usize).min(self.w - 1);
            let cy = (y.max(0.0) as usize).min(self.h - 1);
            self.px[cy * self.w + cx]
        };
        let top = lerp(px(fx, fy), px(fx + 1.0, fy), tx);
        lerp(top, lerp(px(fx, fy + 1.0), px(fx + 1.0, fy + 1.0), tx), ty)
    }
}

pub fn lerp(a: Color, b: Color, t: f32) -> Color {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(seed: u64, x: i64, y: i64) -> f32 {
    let key = (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f) ^ seed;
    (mix(key) >> 40) as f32 / (1u64 << 24) as f32
}

/// Smooth noise from 0 to 1 with one random value for each unit square.
fn noise(seed: u64, x: f32, y: f32) -> f32 {
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = (smooth(x - fx), smooth(y - fy));
    let (ix, iy) = (fx as i64, fy as i64);
    let a = hash(seed, ix, iy);
    let b = hash(seed, ix + 1, iy);
    let c = hash(seed, ix, iy + 1);
    let d = hash(seed, ix + 1, iy + 1);
    a + (b - a) * tx + (c + (d - c) * tx - a - (b - a) * tx) * ty
}

/// A sum of noise with smaller and smaller scales, with a mean of 0.5.
pub fn fractal(seed: u64, x: f32, y: f32, octaves: usize, gain: f32) -> f32 {
    let (mut sum, mut total, mut a, mut f) = (0.0, 0.0, 1.0, 1.0);
    for i in 0..octaves {
        sum += a * noise(seed.wrapping_add(i as u64 * 7919), x * f, y * f);
        total += a;
        a *= gain;
        f *= 2.03;
    }
    sum / total
}

/// Colors that fit together.
#[derive(Clone)]
pub struct Palette(Vec<Color>);

fn hsv(h: f32, s: f32, v: f32) -> Color {
    [5.0, 3.0, 1.0].map(|n| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

impl Palette {
    fn random(r: &mut Rng, example: &Image) -> Self {
        let n = r.index(3, 9);
        if r.chance(0.25) {
            return Self((0..n).map(|_| example.px[r.index(0, example.px.len())]).collect());
        }
        let hue = r.unit();
        let spread = r.pick(&[0.05, 0.15, 0.5]);
        let strength = r.pick(&[0.25, 0.5, 0.9]);
        Self((0..n).map(|_| hsv(hue + r.range(-spread, spread), strength * r.unit(), r.range(0.03, 1.0))).collect())
    }

    fn color(&self, r: &mut Rng) -> Color {
        let c = r.pick(&self.0);
        let light = r.normal() * 0.09;
        c.map(|v| (v + light + r.normal() * 0.03).clamp(0.0, 1.0))
    }
}

/// How a shape gets its colors.
#[derive(Clone)]
enum Fill {
    Flat(Color),
    Linear { a: Color, b: Color, dir: (f32, f32), start: f32, len: f32 },
    Radial { a: Color, b: Color, x: f32, y: f32, r: f32 },
    Fractal { a: Color, b: Color, seed: u64, turn: (f32, f32), scale: (f32, f32), octaves: usize, gain: f32, contrast: f32 },
    Stripes { a: Color, b: Color, dir: (f32, f32), period: f32, part: f32, soft: f32 },
    Checker { a: Color, b: Color, dir: (f32, f32), size: f32 },
    Dots { a: Color, b: Color, dir: (f32, f32), size: f32, radius: f32 },
    /// A grain of single pixels, such as sand or cloth.
    Grain { a: Color, b: Color, seed: u64, size: f32 },
    Example { image: Arc<Image>, x: f32, y: f32, turn: (f32, f32) },
}

impl Fill {
    fn at(&self, x: f32, y: f32) -> Color {
        match self {
            Fill::Flat(c) => *c,
            Fill::Linear { a, b, dir, start, len } => lerp(*a, *b, smooth((x * dir.0 + y * dir.1 - start) / len)),
            Fill::Radial { a, b, x: cx, y: cy, r } => lerp(*a, *b, (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r).min(1.0)),
            Fill::Fractal { a, b, seed, turn, scale, octaves, gain, contrast } => {
                let (u, v) = (x * turn.0 + y * turn.1, y * turn.0 - x * turn.1);
                let t = fractal(*seed, u * scale.0, v * scale.1, *octaves, *gain);
                lerp(*a, *b, (0.5 + (t - 0.5) * contrast).clamp(0.0, 1.0))
            }
            Fill::Stripes { a, b, dir, period, part, soft } => {
                let t = ((x * dir.0 + y * dir.1) / period).rem_euclid(1.0);
                let d = (t - 0.5).abs() - part * 0.5;
                lerp(*a, *b, (0.5 - d * period / soft).clamp(0.0, 1.0))
            }
            Fill::Checker { a, b, dir, size } => {
                let (u, v) = ((x * dir.0 + y * dir.1) / size, (y * dir.0 - x * dir.1) / size);
                let wave = |t: f32| ((t.rem_euclid(2.0) - 1.0).abs() - 0.5) * 2.0 * size;
                let (p, q) = (wave(u).clamp(-1.0, 1.0), wave(v).clamp(-1.0, 1.0));
                lerp(*a, *b, 0.5 + 0.5 * p * q)
            }
            Fill::Dots { a, b, dir, size, radius } => {
                let (u, v) = ((x * dir.0 + y * dir.1) / size, (y * dir.0 - x * dir.1) / size);
                let d = ((u.rem_euclid(1.0) - 0.5).powi(2) + (v.rem_euclid(1.0) - 0.5).powi(2)).sqrt() * size;
                lerp(*a, *b, (radius * size - d + 0.5).clamp(0.0, 1.0))
            }
            Fill::Grain { a, b, seed, size } => lerp(*a, *b, noise(*seed, x / size, y / size)),
            Fill::Example { image, x: sx, y: sy, turn } => {
                let (u, v) = (x * turn.0 + y * turn.1, y * turn.0 - x * turn.1);
                let fold = |t: f32, n: usize| {
                    let m = n as f32 - 1.0;
                    m - ((t.rem_euclid(2.0 * m)) - m).abs()
                };
                image.at(fold(sx + u, image.w), fold(sy + v, image.h))
            }
        }
    }

    fn random(r: &mut Rng, p: &Palette, size: f32, example: &Arc<Image>) -> Self {
        let a = p.color(r);
        // Many textures have a small contrast.
        let near = r.chance(0.6);
        let b = if near { let k = r.range(0.04, 0.3); lerp(a, p.color(r), k) } else { p.color(r) };
        let angle = r.range(0.0, std::f32::consts::TAU);
        let dir = (angle.cos(), angle.sin());
        match r.unit() {
            v if v < 0.27 => Fill::Flat(a),
            v if v < 0.45 => Fill::Linear { a, b, dir, start: r.range(-0.5, 0.5) * size, len: size * r.range(0.5, 3.0) },
            v if v < 0.52 => Fill::Radial { a, b, x: r.range(-0.5, 0.5) * size, y: r.range(-0.5, 0.5) * size, r: size * r.range(0.6, 2.0) },
            v if v < 0.78 => {
                let scale = 1.0 / r.range(1.2f32.ln(), 60.0f32.ln()).exp();
                let stretch = if r.chance(0.5) { 1.0 } else { r.range(2.0, 14.0) };
                Fill::Fractal {
                    a,
                    b,
                    seed: r.next_u64(),
                    turn: dir,
                    scale: (scale, scale / stretch),
                    octaves: r.index(1, 7),
                    gain: r.range(0.35, 0.85),
                    contrast: r.range(1.0, 3.5),
                }
            }
            v if v < 0.84 => {
                let period = r.range(2.5f32.ln(), 30.0f32.ln()).exp();
                Fill::Stripes { a, b, dir, period, part: r.range(0.2, 0.7), soft: r.range(1.0, period.max(1.1)) }
            }
            v if v < 0.88 => Fill::Checker { a, b, dir, size: r.range(2.0, 24.0) },
            v if v < 0.91 => Fill::Dots { a, b, dir, size: r.range(4.0, 20.0), radius: r.range(0.15, 0.45) },
            v if v < 0.95 => Fill::Grain { a, b, seed: r.next_u64(), size: r.range(0.7, 2.5) },
            _ => Fill::Example {
                image: example.clone(),
                x: r.range(0.0, example.w as f32),
                y: r.range(0.0, example.h as f32),
                turn: dir,
            },
        }
    }
}

/// An outline with its center at 0, 0. The values are signed distances in pixels.
enum Shape {
    Ellipse(f32, f32),
    Rect(f32, f32, f32),
    Ring(f32, f32),
    /// The directions and distances of the sides.
    Convex(Vec<(f32, f32, f32)>),
    /// Everything below the line y = 0.
    Below,
    /// A line through these points. The width changes from the first value to the second.
    Curve(Vec<(f32, f32)>, f32, f32),
}

impl Shape {
    fn random(r: &mut Rng, size: f32) -> Self {
        match r.unit() {
            v if v < 0.3 => {
                let k = if r.chance(0.4) { 1.0 } else { r.range(0.2, 1.0) };
                Shape::Ellipse(size, size * k)
            }
            v if v < 0.58 => {
                let h = size * r.range(0.08, 1.0);
                let round = if r.chance(0.6) { 0.0 } else { h * r.unit() };
                Shape::Rect(size, h, round)
            }
            v if v < 0.64 => Shape::Ring(size * 0.8, (size * r.range(0.05, 0.4)).max(0.6)),
            v if v < 0.88 => {
                let n = r.index(3, 8);
                let first = r.unit();
                let sides = (0..n).map(|i| {
                    let a = (i as f32 + first + r.range(-0.3, 0.3)) / n as f32 * std::f32::consts::TAU;
                    (a.cos(), a.sin(), size * r.range(0.35, 0.8))
                });
                Shape::Convex(sides.collect())
            }
            _ => Shape::curve(r, size),
        }
    }

    fn curve(r: &mut Rng, size: f32) -> Self {
        let bend = r.range(-0.8, 0.8) * size;
        let points = (0..=8).map(|i| {
            let t = i as f32 / 4.0 - 1.0;
            (t * size, bend * (1.0 - t * t))
        });
        let w = r.range(0.35, 3.0).min(size * 0.3);
        Shape::Curve(points.collect(), w, w * r.range(0.2, 1.0))
    }

    fn distance(&self, x: f32, y: f32) -> f32 {
        match self {
            Shape::Ellipse(a, b) => {
                let k = ((x / a).powi(2) + (y / b).powi(2)).sqrt();
                let g = ((x / (a * a)).powi(2) + (y / (b * b)).powi(2)).sqrt();
                if g < 1e-9 { -a.min(*b) } else { k * (k - 1.0) / g }
            }
            Shape::Rect(w, h, round) => {
                let (dx, dy) = (x.abs() - w + round, y.abs() - h + round);
                dx.max(dy).min(0.0) + (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() - round
            }
            Shape::Ring(r, t) => ((x * x + y * y).sqrt() - r).abs() - t,
            Shape::Convex(sides) => sides.iter().map(|(a, b, d)| x * a + y * b - d).fold(f32::MIN, f32::max),
            Shape::Below => -y,
            Shape::Curve(points, w0, w1) => {
                let n = (points.len() - 1) as f32;
                let mut best = f32::MAX;
                for (i, p) in points.windows(2).enumerate() {
                    let (dx, dy) = (p[1].0 - p[0].0, p[1].1 - p[0].1);
                    let t = (((x - p[0].0) * dx + (y - p[0].1) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
                    let d = ((x - p[0].0 - t * dx).powi(2) + (y - p[0].1 - t * dy).powi(2)).sqrt();
                    best = best.min(d - (w0 + (w1 - w0) * (i as f32 + t) / n));
                }
                best
            }
        }
    }

    /// The largest distance of a point of the shape from the center.
    fn extent(&self) -> f32 {
        match self {
            Shape::Ellipse(a, b) => a.max(*b),
            Shape::Rect(w, h, _) => (w * w + h * h).sqrt(),
            Shape::Ring(r, t) => r + t,
            // Sides at small angles meet far from the center, so the reach has a limit.
            Shape::Convex(sides) => sides.iter().map(|s| s.2).fold(0.0, f32::max) * 2.5,
            Shape::Below => f32::MAX,
            Shape::Curve(p, w0, w1) => p.iter().map(|p| (p.0 * p.0 + p.1 * p.1).sqrt()).fold(0.0, f32::max) + w0.max(*w1),
        }
    }
}

struct Item {
    shape: Shape,
    x: f32,
    y: f32,
    angle: f32,
    /// The width of the edge in pixels: 1 is sharp, a larger value is out of focus.
    soft: f32,
    opacity: f32,
    fill: Fill,
    /// Waves on the edge: seed, size in pixels, and scale.
    rough: Option<(u64, f32, f32)>,
}

impl Item {
    fn draw(&self, img: &mut Image) {
        self.draw_with(img, 0.0, 0.0, self.soft, self.opacity, None);
    }

    fn draw_with(&self, img: &mut Image, dx: f32, dy: f32, soft: f32, opacity: f32, color: Option<Color>) {
        let (cx, cy) = (self.x + dx, self.y + dy);
        let reach = self.shape.extent() + soft + self.rough.map_or(0.0, |r| r.1) + 1.0;
        let range = |c: f32, n: usize| ((c - reach).max(0.0) as usize, ((c + reach).max(0.0) as usize).saturating_add(1).min(n));
        let ((x0, x1), (y0, y1)) = (range(cx, img.w), range(cy, img.h));
        let (cos, sin) = (self.angle.cos(), self.angle.sin());
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 - cx, y as f32 - cy);
                let (u, v) = (px * cos + py * sin, py * cos - px * sin);
                let mut d = self.shape.distance(u, v);
                if let Some((seed, size, scale)) = self.rough
                    && d.abs() < size + soft
                {
                    d += (fractal(seed, px * scale, py * scale, 5, 0.55) - 0.5) * 2.0 * size;
                }
                let cover = (0.5 - d / soft).clamp(0.0, 1.0) * opacity;
                if cover > 0.0 {
                    let c = color.unwrap_or_else(|| self.fill.at(u, v));
                    let p = &mut img.px[y * img.w + x];
                    *p = lerp(*p, c, cover);
                }
            }
        }
    }
}

/// Everything that the scenes need: the fonts and the training part of the example image.
pub struct Studio {
    pub fonts: Vec<Font>,
    pub example: Arc<Image>,
}

impl Studio {
    pub fn new() -> Self {
        let fonts = [
            include_bytes!("../../../assets/fonts/Inter-Regular.ttf").as_slice(),
            include_bytes!("../../../assets/fonts/Inter-Medium.ttf"),
            include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"),
            include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf"),
        ];
        let fonts = fonts.iter().map(|b| Font::from_bytes(*b, Default::default()).expect("a readable font")).collect();
        let full = example_image();
        Self { fonts, example: Arc::new(full.crop(0, 0, TRAIN_WIDTH, full.h)) }
    }

    /// Writes one line of random text. Returns the end of the line.
    fn text(&self, img: &mut Image, r: &mut Rng, x: f32, y: f32, px: f32, color: Color, letters: usize) -> f32 {
        const ALPHABET: &[u8] = b"eeeeettttaaaooiinnsshhrrddlluucmfwygpbvkxqjzETAOINSHRDLUCMFWYPVBGKJQXZ0123456789.,:;!?()-+/&%#@";
        let font = &self.fonts[r.index(0, self.fonts.len())];
        let mut pen = x;
        for _ in 0..letters {
            if r.chance(0.16) {
                pen += px * 0.28;
                continue;
            }
            let (m, cover) = font.rasterize(r.pick(ALPHABET) as char, px);
            let left = (pen + m.xmin as f32).round() as i64;
            let top = (y - m.ymin as f32 - m.height as f32).round() as i64;
            for (i, c) in cover.iter().enumerate().filter(|(_, c)| **c > 0) {
                let (gx, gy) = (left + (i % m.width) as i64, top + (i / m.width) as i64);
                if (0..img.w as i64).contains(&gx) && (0..img.h as i64).contains(&gy) {
                    let p = &mut img.px[gy as usize * img.w + gx as usize];
                    *p = lerp(*p, color, *c as f32 / 255.0);
                }
            }
            pen += m.advance_width;
            if pen > img.w as f32 {
                break;
            }
        }
        pen
    }

    /// One random drawing for tests, without a crop of the example image.
    pub fn image_without_example(&self, r: &mut Rng, size: usize) -> Image {
        let kind = r.range(0.12, 1.0);
        self.image_of_kind(r, size, kind)
    }

    /// One random training image.
    pub fn image(&self, r: &mut Rng, size: usize) -> Image {
        let kind = r.unit();
        self.image_of_kind(r, size, kind)
    }

    fn image_of_kind(&self, r: &mut Rng, size: usize, kind: f32) -> Image {
        if kind < 0.12 {
            let (x, y) = (r.index(0, self.example.w - size + 1), r.index(0, self.example.h - size + 1));
            return self.example.crop(x, y, size, size);
        }
        // Some images are drawn at the double size and reduced, as photos on the web are.
        let double = r.chance(0.3);
        let n = if double { size * 2 } else { size };
        let mut img = match kind {
            k if k < 0.58 => self.leaves(r, n),
            k if k < 0.74 => self.landscape(r, n),
            k if k < 0.92 => self.screen(r, n),
            _ => {
                let p = Palette::random(r, &self.example);
                let fill = Fill::random(r, &p, n as f32, &self.example);
                let mut img = Image::new(n, n, [0.5; 3]);
                paint(&mut img, &fill);
                img
            }
        };
        if double {
            img = crate::degrade::halve(&img, r.pick(&[crate::degrade::Filter::Cubic, crate::degrade::Filter::Box]));
        }
        finish(r, &mut img, kind >= 0.74 && kind < 0.92);
        img.quantize()
    }

    fn leaves(&self, r: &mut Rng, n: usize) -> Image {
        let size = n as f32;
        let p = Palette::random(r, &self.example);
        let mut img = Image::new(n, n, [0.5; 3]);
        paint(&mut img, &Fill::random(r, &p, size, &self.example));
        let (small, large) = (r.pick(&[1.0, 2.0, 5.0]), size * r.range(0.15, 0.6));
        let count = (n * n) as f32 / (6.3 * small * small * (large / small).ln()) * r.range(0.3, 1.5);
        let focus = r.pick(&[1.0, 1.0, 1.3, 2.0]);
        let organic = r.unit();
        for _ in 0..(count as usize).min(6000) {
            // The number of shapes falls with the third power of the size, so each octave of
            // sizes covers the same area.
            let u = r.unit();
            let s = (small.powi(-2) + u * (large.powi(-2) - small.powi(-2))).powf(-0.5);
            let soft = if r.chance(0.8) { focus } else { r.range(1.0, 8.0).min(s.max(1.0)) };
            let item = Item {
                shape: Shape::random(r, s),
                x: r.range(-0.1, 1.1) * size,
                y: r.range(-0.1, 1.1) * size,
                angle: if r.chance(0.2) { 0.0 } else { r.range(0.0, std::f32::consts::TAU) },
                soft,
                opacity: if r.chance(0.85) { 1.0 } else { r.range(0.2, 0.9) },
                fill: Fill::random(r, &p, s, &self.example),
                rough: r.chance(organic).then(|| (r.next_u64(), s * r.range(0.05, 0.6), r.range(0.5, 4.0) / s)),
            };
            if s > 6.0 && r.chance(0.25) {
                let (d, w) = (s * r.range(0.05, 0.4), s * r.range(0.1, 0.8));
                item.draw_with(&mut img, d, d, w.max(1.0), r.range(0.15, 0.5), Some([0.0; 3]));
            }
            item.draw(&mut img);
        }
        if r.chance(0.35) {
            self.strands(r, &mut img, &p);
        }
        if r.chance(0.25) {
            for _ in 0..r.index(1, 6) {
                let px = r.range(8.0, 48.0);
                let c = p.color(r);
                let (x, y, k) = (r.range(-0.2, 0.7) * size, r.unit() * size, r.index(3, 24));
                self.text(&mut img, r, x, y, px, c, k);
            }
        }
        img
    }

    /// Hair, grass or wires: many thin curves with almost the same direction.
    fn strands(&self, r: &mut Rng, img: &mut Image, p: &Palette) {
        let n = img.w as f32;
        let (angle, spread, len) = (r.range(0.0, 6.3), r.range(0.02, 0.5), r.range(0.05, 0.4) * n);
        let (cx, cy, area) = (r.unit() * n, r.unit() * n, r.range(0.1, 0.7) * n);
        for _ in 0..r.index(30, 400) {
            let k = r.range(0.4, 1.0);
            Item {
                shape: Shape::curve(r, len * k),
                x: cx + r.normal() * area * 0.5,
                y: cy + r.normal() * area * 0.5,
                angle: angle + r.normal() * spread,
                soft: 1.0,
                opacity: r.range(0.4, 1.0),
                fill: Fill::Flat(p.color(r)),
                rough: None,
            }
            .draw(img);
        }
    }

    fn landscape(&self, r: &mut Rng, n: usize) -> Image {
        let size = n as f32;
        let p = Palette::random(r, &self.example);
        let mut img = Image::new(n, n, [0.5; 3]);
        let (a, b) = (p.color(r), p.color(r));
        let sky = Fill::Linear { a, b: lerp(b, [1.0; 3], 0.3), dir: (0.0, 1.0), start: 0.0, len: size * r.range(0.4, 1.0) };
        paint(&mut img, &sky);
        if r.chance(0.5) {
            // Clouds.
            let (seed, sx, c) = (r.next_u64(), r.range(20.0, 90.0), lerp(p.color(r), [1.0; 3], 0.6));
            let (sy, cut) = (sx / r.range(1.0, 5.0), r.range(0.35, 0.6));
            for (i, px) in img.px.iter_mut().enumerate() {
                let t = fractal(seed, (i % n) as f32 / sx, (i / n) as f32 / sy, 6, 0.55);
                *px = lerp(*px, c, smooth((t - cut) * 5.0) * 0.8);
            }
        } else if r.chance(0.5) {
            for _ in 0..r.index(20, 300) {
                let i = r.index(0, n * n);
                img.px[i] = lerp(img.px[i], [1.0; 3], r.unit());
            }
        }
        if r.chance(0.5) {
            let (x, y, s) = (r.unit() * size, r.range(0.05, 0.6) * size, r.range(0.02, 0.1) * size);
            let glow = |soft: f32, opacity: f32| Item {
                shape: Shape::Ellipse(s, s),
                x,
                y,
                angle: 0.0,
                soft,
                opacity,
                fill: Fill::Flat([1.0, 0.95, 0.85]),
                rough: None,
            };
            glow(s * 6.0, 0.4).draw(&mut img);
            glow(1.0, 1.0).draw(&mut img);
        }
        let layers = r.index(2, 8);
        let haze = p.color(r);
        for i in 0..layers {
            let near = (i + 1) as f32 / layers as f32;
            let base = p.color(r);
            let c = lerp(haze, base.map(|v| v * 0.6), near);
            let kind = r.unit();
            let fill = if kind < 0.4 { Fill::Flat(c) } else { Fill::Fractal {
                a: c.map(|v| v * 0.6),
                b: lerp(c, [1.0; 3], 0.15),
                seed: r.next_u64(),
                turn: (1.0, 0.0),
                scale: (r.range(0.02, 0.4), r.range(0.02, 0.6)),
                octaves: 6,
                gain: r.range(0.4, 0.8),
                contrast: r.range(1.0, 3.0),
            } };
            let y = size * (0.25 + 0.75 * near * r.range(0.8, 1.1));
            Item {
                shape: Shape::Below,
                x: size * 0.5,
                y,
                angle: r.normal() * 0.12,
                soft: 1.0 + (1.0 - near) * r.unit(),
                opacity: 1.0,
                fill,
                rough: Some((r.next_u64(), size * r.range(0.02, 0.3), r.range(0.5, 8.0) / size)),
            }
            .draw(&mut img);
            if r.chance(0.45) {
                // Trees or grass on the ridge.
                let (tall, c) = (size * 0.12 * near * r.unit() + 3.0, c.map(|v| v * r.range(0.3, 0.9)));
                let tree = r.chance(0.5);
                for _ in 0..r.index(20, 160) {
                    let (x, y) = (r.unit() * size, y + r.normal() * size * 0.06 + tall * 0.3);
                    let t = tall * r.range(0.3, 1.0);
                    let shape = if tree { Shape::Convex(vec![(0.95, -0.3, t * 0.25), (-0.95, -0.3, t * 0.25), (0.0, 1.0, t)]) } else { Shape::curve(r, t) };
                    let angle = if tree { 0.0 } else { std::f32::consts::FRAC_PI_2 + r.normal() * 0.3 };
                    let rough = tree.then(|| (r.next_u64(), t * 0.2, 3.0 / t));
                    let c = c.map(|v| v * r.range(0.8, 1.2));
                    Item { shape, x, y, angle, soft: 1.0, opacity: 1.0, fill: Fill::Flat(c), rough }.draw(&mut img);
                }
            }
        }
        img
    }

    /// A screen with panels, thin borders, icons and lines of text.
    fn screen(&self, r: &mut Rng, n: usize) -> Image {
        let size = n as f32;
        let dark = r.chance(0.5);
        let p = Palette::random(r, &self.example);
        let grey = |v: f32| { let v = if dark { v } else { 1.0 - v }; [v, v, v * 1.02] };
        let mut img = Image::new(n, n, grey(r.range(0.0, 0.15)).map(|v| v.clamp(0.0, 1.0)));
        for _ in 0..r.index(2, 14) {
            let (w, h) = (r.range(0.05, 0.5) * size, r.range(0.03, 0.4) * size);
            let (mut x, mut y, mut w, mut h) = (r.unit() * size, r.unit() * size, w, h);
            // Panels of real programs start on a pixel, so most of the edges do that here.
            if r.chance(0.6) {
                (x, y, w, h) = (x.floor() + 0.5, y.floor() + 0.5, w.floor() + 1.0, h.floor() + 1.0);
            }
            let round = if r.chance(0.5) { 0.0 } else { r.range(1.0, 12.0).min(w).min(h) };
            let back = if r.chance(0.7) { Fill::Flat(grey(r.range(0.05, 0.4))) } else { Fill::random(r, &p, w, &self.example) };
            let item = |w: f32, h: f32, round: f32, fill: Fill| Item {
                shape: Shape::Rect(w, h, round),
                x,
                y,
                angle: 0.0,
                soft: 1.0,
                opacity: 1.0,
                fill,
                rough: None,
            };
            if r.chance(0.4) {
                item(w, h, round, Fill::Flat([0.0; 3])).draw_with(&mut img, 0.0, 3.0, 12.0, 0.4, Some([0.0; 3]));
            }
            if r.chance(0.6) {
                let line = if r.chance(0.7) { grey(r.range(0.2, 0.8)) } else { p.color(r) };
                item(w + 1.0, h + 1.0, if round > 0.0 { round + 1.0 } else { 0.0 }, Fill::Flat(line)).draw(&mut img);
            }
            item(w, h, round, back).draw(&mut img);
        }
        for _ in 0..r.index(2, 12) {
            let s = r.range(3.0, 14.0);
            Item {
                shape: Shape::random(r, s),
                x: r.unit() * size,
                y: r.unit() * size,
                angle: r.pick(&[0.0, 0.785, 1.571]),
                soft: 1.0,
                opacity: 1.0,
                fill: Fill::Flat(p.color(r)),
                rough: None,
            }
            .draw(&mut img);
        }
        for _ in 0..r.index(1, 6) {
            let px = r.range(9.0f32.ln(), 40.0f32.ln()).exp();
            let c = if r.chance(0.7) { grey(r.range(0.5, 1.0)) } else { p.color(r) };
            let (x, y) = (r.range(-0.05, 0.6) * size, r.unit() * size);
            let len = r.index(4, 60);
            for line in 0..r.index(1, 9) {
                self.text(&mut img, r, x, y + line as f32 * (px * 1.35).round(), px, c, len);
            }
        }
        img
    }
}

/// The columns of the example image that the training can use. The columns to the right of
/// [`TEST_LEFT`] are only for tests.
pub const TRAIN_WIDTH: usize = 480;
pub const TEST_LEFT: usize = 496;

pub fn example_image() -> Image {
    Image::from_png(include_bytes!("../../../examples/sierra_dusk.png"))
}

fn paint(img: &mut Image, fill: &Fill) {
    let w = img.w;
    for (i, p) in img.px.iter_mut().enumerate() {
        *p = fill.at((i % w) as f32, (i / w) as f32);
    }
}

/// Light, contrast and a small blur for the complete image.
fn finish(r: &mut Rng, img: &mut Image, flat: bool) {
    let (w, h) = (img.w as f32, img.h as f32);
    if !flat {
        let light = (r.normal() * 0.25, r.normal() * 0.25);
        let (contrast, gamma) = (r.range(0.6, 1.25), r.range(0.7, 1.5));
        let middle = r.range(0.35, 0.65);
        for (i, p) in img.px.iter_mut().enumerate() {
            let (x, y) = ((i % img.w) as f32 / w - 0.5, (i / img.w) as f32 / h - 0.5);
            let k = 1.0 + x * light.0 + y * light.1;
            *p = p.map(|v| ((v.clamp(0.0, 1.0).powf(gamma) * k - 0.5) * contrast + middle).clamp(0.0, 1.0));
        }
    }
    if r.chance(if flat { 0.15 } else { 0.55 }) {
        let sigma = r.range(0.3, 0.9);
        *img = crate::degrade::blur(img, sigma);
    }
}
