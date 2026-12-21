//! The built-in brushes and patterns. Formulas draw all tips and patterns.

use std::f32::consts::{PI, TAU};
use std::sync::{Arc, LazyLock};

use super::brush::*;
use super::tip::{Pattern, TipImage};
use super::util::{hash01, pixel_noise};
use crate::rt_core::color::BlendMode;

/// A named group of brushes.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub brushes: Vec<Arc<Brush>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub groups: Vec<Group>,
}

impl Library {
    /// All brushes with the name of their group.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Arc<Brush>)> {
        self.groups.iter().flat_map(|g| g.brushes.iter().map(move |b| (g.name.as_str(), b)))
    }

    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.brushes.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Group number and position of a brush. The name does not need the same case.
    pub fn position(&self, name: &str) -> Option<(usize, usize)> {
        let find = |same: &dyn Fn(&str) -> bool| {
            self.groups.iter().enumerate().find_map(|(g, group)| group.brushes.iter().position(|b| same(&b.name)).map(|i| (g, i)))
        };
        find(&|n| n == name).or_else(|| find(&|n| n.eq_ignore_ascii_case(name)))
    }

    pub fn get(&self, name: &str) -> Option<&Arc<Brush>> {
        let (g, i) = self.position(name)?;
        self.groups.get(g)?.brushes.get(i)
    }

    pub fn group_mut(&mut self, name: &str) -> &mut Group {
        let i = match self.groups.iter().position(|g| g.name == name) {
            Some(i) => i,
            None => {
                self.groups.push(Group { name: name.into(), brushes: Vec::new() });
                self.groups.len() - 1
            }
        };
        &mut self.groups[i]
    }

    /// A name that no brush has: `name`, `name 2`, `name 3` and so on.
    pub fn free_name(&self, name: &str) -> String {
        let name = if name.trim().is_empty() { "Brush" } else { name.trim() };
        if self.position(name).is_none() {
            return name.to_string();
        }
        (2..).map(|i| format!("{name} {i}")).find(|n| self.position(n).is_none()).unwrap_or_default()
    }
}

/// Smooth noise that repeats after `period` cells in x and in y, 0 to 1.
fn noise(x: f32, y: f32, period: (i32, i32), seed: u32) -> f32 {
    let (xf, yf) = (x.floor(), y.floor());
    let (i, j, u, v) = (xf as i32, yf as i32, x - xf, y - yf);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let g = |i: i32, j: i32| pixel_noise(i.rem_euclid(period.0), j.rem_euclid(period.1), seed);
    let (u, v) = (s(u), s(v));
    let (a, b) = (g(i, j) + (g(i + 1, j) - g(i, j)) * u, g(i, j + 1) + (g(i + 1, j + 1) - g(i, j + 1)) * u);
    a + (b - a) * v
}

/// Several octaves of noise. `size` is the side of the image that repeats.
fn fractal(x: f32, y: f32, size: f32, cells: i32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut weight, mut total) = (0.0, 1.0, 0.0);
    for o in 0..octaves {
        let n = cells << o;
        sum += weight * noise(x / size * n as f32, y / size * n as f32, (n, n), seed.wrapping_add(o * 977));
        total += weight;
        weight *= 0.55;
    }
    sum / total
}

const PATTERNS: &[&str] = &["Paper Fine", "Paper Rough", "Watercolor Paper", "Canvas", "Linen", "Grain", "Concrete", "Clouds", "Cross Hatch", "Wood"];

fn draw_pattern(name: &str) -> Option<Pattern> {
    let n = 256u32;
    let size = n as f32;
    let stretch = |v: f32, k: f32| ((v - 0.5) * k + 0.5).clamp(0.0, 1.0);
    let f: Box<dyn Fn(f32, f32) -> f32> = match name {
        "Paper Fine" => Box::new(move |x, y| stretch(0.55 * fractal(x, y, size, 64, 2, 11) + 0.45 * fractal(x, y, size, 16, 3, 12), 2.4)),
        "Paper Rough" => Box::new(move |x, y| stretch(fractal(x, y, size, 32, 3, 21), 2.8)),
        "Watercolor Paper" => Box::new(move |x, y| {
            // Rounded hills with narrow valleys.
            let v = fractal(x, y, size, 20, 3, 31);
            stretch(1.0 - (2.0 * v - 1.0).abs() * 1.6, 1.5)
        }),
        "Canvas" | "Linen" => {
            let (threads, seed) = if name == "Canvas" { (32.0, 41) } else { (64.0, 42) };
            Box::new(move |x, y| {
                let (u, v) = (x / size * threads, y / size * threads);
                let over = (u.floor() as i32 + v.floor() as i32) % 2 == 0;
                let (a, b) = ((u.fract() * PI).sin(), (v.fract() * PI).sin());
                let weave = if over { a.powf(0.6) * (0.6 + 0.4 * b) } else { b.powf(0.6) * (0.6 + 0.4 * a) };
                (weave * 0.85 + 0.3 * (fractal(x, y, size, 32, 2, seed) - 0.4)).clamp(0.0, 1.0)
            })
        }
        "Grain" => Box::new(move |x, y| stretch(0.5 * pixel_noise(x as i32, y as i32, 51) + 0.5 * noise(x / 2.0, y / 2.0, (128, 128), 52), 1.5)),
        "Concrete" => Box::new(move |x, y| {
            let holes = fractal(x, y, size, 24, 2, 61);
            stretch(0.35 + 0.65 * fractal(x, y, size, 6, 5, 62), 1.8) * if holes < 0.3 { holes / 0.3 } else { 1.0 }
        }),
        "Clouds" => Box::new(move |x, y| stretch(fractal(x, y, size, 4, 5, 71), 2.2)),
        "Cross Hatch" => Box::new(move |x, y| {
            let line = |t: f32| (1.0 - (t.rem_euclid(1.0) - 0.5).abs() * 5.0).clamp(0.0, 1.0);
            line((x + y) / 16.0).max(line((x - y) / 16.0)) * (0.7 + 0.3 * pixel_noise(x as i32, y as i32, 81))
        }),
        "Wood" => Box::new(move |x, y| {
            let bend = 3.0 * fractal(x, y, size, 3, 2, 91);
            // The fibers are 32 pixels long and 1 pixel wide, so the image has 8 x 256 cells.
            (0.5 + 0.35 * ((y / size * 14.0 + bend) * TAU).sin() + 0.4 * (noise(x / 32.0, y, (8, 256), 92) - 0.5)).clamp(0.0, 1.0)
        }),
        _ => return None,
    };
    let data = (0..n * n).map(|i| (f((i % n) as f32 + 0.5, (i / n) as f32 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
    Pattern::new(name, n, n, data).ok()
}

static DRAWN: LazyLock<Vec<Arc<Pattern>>> = LazyLock::new(|| PATTERNS.iter().filter_map(|n| draw_pattern(n)).map(Arc::new).collect());

/// A built-in pattern by name.
pub fn pattern(name: &str) -> Option<Arc<Pattern>> {
    DRAWN.iter().find(|p| p.name.eq_ignore_ascii_case(name)).cloned()
}

pub fn pattern_names() -> Vec<&'static str> {
    PATTERNS.to_vec()
}

fn sampled(images: Vec<TipImage>) -> Tip {
    Tip::Sampled(SampledTip { images: images.into_iter().map(Arc::new).collect(), ranks: Vec::new() })
}

fn edge(d: f32) -> f32 {
    (d + 0.5).clamp(0.0, 1.0)
}

/// A round mark with grain and an uneven border, for dry media.
fn grain_tip(n: u32, seed: u32, cells: i32, density: f32, rough: f32) -> TipImage {
    let c = n as f32 / 2.0;
    TipImage::from_fn(n, n, |x, y| {
        let (dx, dy) = (x - c, y - c);
        let a = dy.atan2(dx) / TAU + 0.5;
        let border = c * (0.86 - rough * noise(a * 14.0, 0.0, (14, 1), seed + 5));
        let g = fractal(x, y, n as f32, cells, 3, seed);
        edge(border - dx.hypot(dy)) * ((g - (1.0 - density)) * 5.0).clamp(0.0, 1.0)
    })
}

/// Drops of different sizes. The larger drops are near the centre.
fn drops_tip(n: u32, seed: u32, count: u32, largest: f32, spread: f32) -> TipImage {
    let c = n as f32 / 2.0;
    let drops: Vec<(f32, f32, f32)> = (0..count)
        .map(|i| {
            let (r, a, s) = (hash01(seed, i, 0), hash01(seed, i, 1) * TAU, hash01(seed, i, 2));
            let radius = (largest * s * s * s).max(0.9);
            let d = (c - radius - 1.0) * r.powf(spread);
            (c + d * a.cos(), c + d * a.sin(), radius)
        })
        .collect();
    TipImage::from_fn(n, n, |x, y| drops.iter().map(|(px, py, r)| edge(r - (x - px).hypot(y - py))).fold(0.0, f32::max))
}

/// Separate hairs in a flat or round bundle.
fn hairs_tip(n: u32, seed: u32, count: u32, flat: f32) -> TipImage {
    let c = n as f32 / 2.0;
    let hairs: Vec<(f32, f32, f32, f32)> = (0..count)
        .map(|i| {
            let (r, a) = (hash01(seed, i, 0).sqrt() * (c - 3.0), hash01(seed, i, 1) * TAU);
            (c + r * a.cos(), c + r * a.sin() * flat, 0.8 + 1.6 * hash01(seed, i, 2), 0.4 + 0.6 * hash01(seed, i, 3))
        })
        .collect();
    TipImage::from_fn(n, n, |x, y| hairs.iter().map(|(px, py, r, a)| edge(r - (x - px).hypot(y - py)) * a).fold(0.0, f32::max))
}

/// A leaf with a point at both ends and a light middle vein.
fn leaf(u: f32, v: f32, width: f32) -> f32 {
    if !(0.0..=1.0).contains(&u) {
        return 0.0;
    }
    let half = width * (u * PI).sin().powf(0.8) * (1.0 - 0.35 * u);
    let vein = 1.0 - 0.6 * (1.0 - (v.abs() / 0.012).min(1.0));
    ((half - v.abs()) * 60.0 + 0.5).clamp(0.0, 1.0) * vein
}

fn leaves_tip(kind: u32) -> TipImage {
    let n = 128u32;
    TipImage::from_fn(n, n, |x, y| {
        let (x, y) = (x / n as f32, y / n as f32);
        // Several leaves on one stem from the lower middle to the top.
        let part = |ox: f32, oy: f32, angle: f32, size: f32, width: f32| {
            let (s, c) = angle.to_radians().sin_cos();
            let (dx, dy) = (x - ox, oy - y);
            leaf((dx * c + dy * s) / size, (dy * c - dx * s) / size, width)
        };
        match kind {
            0 => part(0.5, 0.98, 90.0, 0.95, 0.3),
            1 => [(90.0, 0.5), (45.0, 0.48), (135.0, 0.48), (8.0, 0.42), (172.0, 0.42)]
                .iter()
                .map(|(a, s)| part(0.5, 0.62, *a, *s, 0.22))
                .fold(edge(1.2 - (x - 0.5).abs() * 128.0) * (y > 0.6) as u8 as f32, f32::max),
            _ => {
                let mut v = edge(1.0 - (x - 0.5).abs() * 128.0) * (y > 0.08) as u8 as f32;
                for i in 0..9 {
                    let oy = 0.95 - i as f32 * 0.1;
                    let size = 0.44 - i as f32 * 0.035;
                    v = v.max(part(0.5, oy, 32.0, size, 0.16)).max(part(0.5, oy, 148.0, size, 0.16));
                }
                v
            }
        }
    })
}

fn grass_tip(seed: u32) -> TipImage {
    let n = 128u32;
    let blades: Vec<(f32, f32, f32)> =
        (0..7).map(|i| (0.3 + 0.4 * hash01(seed, i, 0), 0.5 + 0.45 * hash01(seed, i, 1), (hash01(seed, i, 2) - 0.5) * 0.7)).collect();
    TipImage::from_fn(n, n, |x, y| {
        let (x, y) = (x / n as f32, 1.0 - y / n as f32);
        blades
            .iter()
            .map(|(px, height, bend)| {
                let t = y / height;
                if t > 1.0 { 0.0 } else { edge((0.022 * (1.0 - t) - (x - px - bend * t * t * height).abs()) * 128.0) }
            })
            .fold(0.0, f32::max)
    })
}

fn petals_tip(count: f32) -> TipImage {
    TipImage::from_fn(128, 128, |x, y| {
        let (dx, dy) = (x - 64.0, y - 64.0);
        let (r, a) = (dx.hypot(dy) / 62.0, dy.atan2(dx));
        let petal = 0.45 + 0.55 * (a * count * 0.5).cos().abs().powf(0.7);
        edge((petal - r) * 62.0) * if r < 0.16 { 0.35 } else { 0.75 + 0.25 * r }
    })
}

fn sponge_tip(seed: u32) -> TipImage {
    TipImage::from_fn(160, 160, |x, y| {
        let r = (x - 80.0).hypot(y - 80.0) / 80.0;
        let v = fractal(x, y, 160.0, 14, 3, seed);
        ((v - 0.52 - 0.3 * (r - 0.55).max(0.0)) * 9.0).clamp(0.0, 1.0) * ((1.0 - r) * 6.0).clamp(0.0, 1.0)
    })
}

fn rough_edge_tip(seed: u32) -> TipImage {
    TipImage::from_fn(96, 96, |x, y| {
        let (dx, dy) = (x - 48.0, y - 48.0);
        let a = dy.atan2(dx) / TAU + 0.5;
        edge(46.0 - 7.0 * noise(a * 22.0, 0.0, (22, 1), seed) - dx.hypot(dy))
    })
}

fn size_pen(minimum: f32) -> ShapeDynamics {
    ShapeDynamics { enabled: true, size: Dynamic::pen(minimum), ..ShapeDynamics::default() }
}

fn turn(mut s: ShapeDynamics, control: Control, jitter: f32) -> ShapeDynamics {
    s.enabled = true;
    s.angle = Dynamic { control, jitter, ..Dynamic::default() };
    s
}

fn opacity_pen(minimum: f32) -> Transfer {
    Transfer { enabled: true, opacity: Dynamic::pen(minimum), ..Transfer::default() }
}

fn flow_pen(minimum: f32) -> Transfer {
    Transfer { enabled: true, flow: Dynamic::pen(minimum), ..Transfer::default() }
}

fn texture(name: &str, scale: f32, depth: f32, mode: TextureMode, each_tip: bool) -> Texture {
    Texture { enabled: true, pattern: pattern(name), scale, depth, mode, each_tip, ..Texture::default() }
}

fn spread(amount: f32, count: u32) -> Scatter {
    Scatter { enabled: true, amount, both_axes: true, count, ..Scatter::default() }
}

fn bristle(shape: BristleShape, bristles: f32, length: f32, thickness: f32, stiffness: f32) -> Tip {
    Tip::Bristle(BristleTip { shape, bristles, length, thickness, stiffness })
}

static BUILT_IN: LazyLock<Arc<Library>> = LazyLock::new(|| Arc::new(build()));

/// The built-in library. The first call draws the tips.
pub fn built_in() -> Arc<Library> {
    BUILT_IN.clone()
}

fn build() -> Library {
    use TextureMode as T;
    let mut lib = Library::default();
    let mut add = |group: &str, name: &str, b: Brush| {
        lib.group_mut(group).brushes.push(Arc::new(Brush { name: name.into(), ..b }));
    };
    let d = Brush::default;
    let smooth = |amount| Smoothing { amount, ..Smoothing::default() };

    let g = "General";
    add(g, "Hard Round", Brush { spacing: 10.0, ..Brush::round(30.0, 100.0) });
    add(g, "Soft Round", Brush { spacing: 10.0, ..Brush::round(60.0, 0.0) });
    add(g, "Hard Round Pressure Size", Brush { spacing: 8.0, shape: size_pen(0.0), ..Brush::round(30.0, 100.0) });
    add(g, "Hard Round Pressure Opacity", Brush { spacing: 8.0, transfer: opacity_pen(0.0), ..Brush::round(30.0, 100.0) });
    add(g, "Soft Round Pressure Opacity", Brush { spacing: 8.0, transfer: opacity_pen(0.0), ..Brush::round(60.0, 0.0) });

    let g = "Pencils";
    let pencil = |n, density| sampled(vec![grain_tip(48, n, 12, density, 0.12)]);
    add(
        g,
        "Pencil HB",
        Brush {
            size: 6.0,
            spacing: 12.0,
            flow: 70.0,
            tip: pencil(1, 0.62),
            shape: turn(size_pen(45.0), Control::Off, 100.0),
            transfer: opacity_pen(8.0),
            texture: texture("Paper Fine", 60.0, 65.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Pencil 4B",
        Brush {
            size: 14.0,
            spacing: 10.0,
            flow: 75.0,
            tip: pencil(2, 0.6),
            shape: turn(size_pen(30.0), Control::Off, 100.0),
            transfer: opacity_pen(5.0),
            texture: texture("Paper Fine", 80.0, 70.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Pencil Shading",
        Brush {
            size: 46.0,
            spacing: 7.0,
            flow: 22.0,
            roundness: 40.0,
            tip: Tip::Round { hardness: 30.0 },
            shape: turn(size_pen(50.0), Control::PenTilt, 0.0),
            transfer: opacity_pen(5.0),
            texture: texture("Paper Rough", 70.0, 85.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Pencil Point",
        Brush {
            size: 40.0,
            spacing: 2.0,
            flow: 80.0,
            tip: Tip::Erodible(ErodibleTip { shape: ErodibleShape::Point, softness: 35.0 }),
            transfer: opacity_pen(20.0),
            texture: texture("Paper Fine", 70.0, 50.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Colored Pencil",
        Brush {
            size: 10.0,
            spacing: 14.0,
            flow: 60.0,
            opacity: 90.0,
            tip: pencil(3, 0.55),
            shape: turn(size_pen(60.0), Control::Off, 100.0),
            transfer: opacity_pen(10.0),
            texture: texture("Watercolor Paper", 60.0, 60.0, T::Multiply, true),
            ..d()
        },
    );

    let g = "Chalk and Charcoal";
    add(
        g,
        "Chalk",
        Brush {
            size: 36.0,
            spacing: 9.0,
            flow: 85.0,
            tip: sampled(vec![grain_tip(96, 14, 16, 0.6, 0.2)]),
            shape: turn(size_pen(70.0), Control::Off, 15.0),
            transfer: opacity_pen(25.0),
            texture: texture("Paper Rough", 100.0, 80.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Chalk Block",
        Brush {
            size: 44.0,
            spacing: 3.0,
            flow: 70.0,
            tip: Tip::Erodible(ErodibleTip { shape: ErodibleShape::Square, softness: 40.0 }),
            transfer: opacity_pen(20.0),
            texture: texture("Paper Rough", 120.0, 85.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Soft Pastel",
        Brush {
            size: 48.0,
            spacing: 7.0,
            flow: 45.0,
            tip: Tip::Round { hardness: 55.0 },
            noise: true,
            shape: size_pen(70.0),
            transfer: opacity_pen(20.0),
            texture: texture("Canvas", 100.0, 60.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Charcoal Stick",
        Brush {
            size: 42.0,
            spacing: 6.0,
            flow: 55.0,
            roundness: 45.0,
            angle: 20.0,
            tip: sampled(vec![grain_tip(96, 24, 20, 0.66, 0.1)]),
            shape: turn(size_pen(75.0), Control::Off, 6.0),
            transfer: opacity_pen(8.0),
            texture: texture("Paper Rough", 80.0, 95.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Charcoal Vine",
        Brush {
            size: 24.0,
            spacing: 8.0,
            flow: 30.0,
            tip: Tip::Round { hardness: 20.0 },
            noise: true,
            shape: size_pen(50.0),
            transfer: opacity_pen(5.0),
            texture: texture("Paper Fine", 130.0, 90.0, T::Subtract, true),
            ..d()
        },
    );
    add(
        g,
        "Wax Crayon",
        Brush {
            size: 22.0,
            spacing: 8.0,
            flow: 90.0,
            tip: sampled(vec![grain_tip(64, 34, 14, 0.75, 0.16)]),
            shape: turn(size_pen(80.0), Control::Off, 100.0),
            texture: texture("Watercolor Paper", 90.0, 70.0, T::Height, true),
            ..d()
        },
    );

    let g = "Inks";
    add(g, "Technical Pen", Brush { spacing: 5.0, smoothing: smooth(15.0), ..Brush::round(5.0, 100.0) });
    add(g, "Brush Pen", Brush { spacing: 3.0, shape: size_pen(2.0), smoothing: smooth(20.0), ..Brush::round(26.0, 98.0) });
    add(
        g,
        "Nib Pen",
        Brush { spacing: 4.0, roundness: 30.0, angle: 40.0, shape: size_pen(20.0), smoothing: smooth(12.0), ..Brush::round(12.0, 100.0) },
    );
    add(g, "Calligraphy Flat", Brush { spacing: 2.0, roundness: 12.0, angle: 45.0, smoothing: smooth(12.0), ..Brush::round(34.0, 100.0) });
    add(
        g,
        "Calligraphy Tilt",
        Brush {
            spacing: 2.0,
            roundness: 15.0,
            shape: turn(size_pen(40.0), Control::PenTilt, 0.0),
            smoothing: smooth(12.0),
            ..Brush::round(34.0, 100.0)
        },
    );
    add(
        g,
        "Rough Ink",
        Brush {
            size: 22.0,
            spacing: 6.0,
            tip: sampled(vec![rough_edge_tip(3), rough_edge_tip(8), rough_edge_tip(13)]),
            shape: turn(size_pen(15.0), Control::Off, 100.0),
            ..d()
        },
    );
    add(
        g,
        "Dry Ink",
        Brush {
            size: 34.0,
            spacing: 3.0,
            tip: sampled(vec![hairs_tip(96, 6, 90, 0.8)]),
            shape: turn(size_pen(45.0), Control::Direction, 0.0),
            texture: texture("Paper Fine", 100.0, 55.0, T::Subtract, false),
            ..d()
        },
    );

    let g = "Markers";
    add(
        g,
        "Marker Chisel",
        Brush { spacing: 3.0, roundness: 30.0, angle: 30.0, opacity: 80.0, mode: PaintMode::Blend(BlendMode::Multiply), ..Brush::round(28.0, 95.0) },
    );
    add(
        g,
        "Marker Round",
        Brush {
            spacing: 6.0,
            opacity: 85.0,
            wet_edges: false,
            transfer: opacity_pen(60.0),
            mode: PaintMode::Blend(BlendMode::Multiply),
            ..Brush::round(20.0, 90.0)
        },
    );
    add(
        g,
        "Highlighter",
        Brush { spacing: 3.0, roundness: 25.0, angle: 90.0, opacity: 45.0, mode: PaintMode::Blend(BlendMode::Multiply), ..Brush::round(36.0, 100.0) },
    );
    add(
        g,
        "Felt Tip",
        Brush {
            size: 10.0,
            spacing: 6.0,
            tip: sampled(vec![rough_edge_tip(21)]),
            shape: turn(size_pen(70.0), Control::Off, 100.0),
            opacity: 92.0,
            ..d()
        },
    );

    let g = "Oil";
    let oil = |t: Tip| Brush { size: 60.0, spacing: 4.0, tip: t, flow: 85.0, ..Brush::default() };
    add(g, "Oil Round", oil(bristle(BristleShape::RoundBlunt, 70.0, 110.0, 70.0, 45.0)));
    add(g, "Oil Flat", oil(bristle(BristleShape::FlatBlunt, 80.0, 90.0, 60.0, 60.0)));
    add(g, "Oil Filbert", oil(bristle(BristleShape::FlatCurve, 75.0, 120.0, 65.0, 45.0)));
    add(g, "Oil Fan", oil(bristle(BristleShape::FlatFan, 35.0, 140.0, 40.0, 35.0)));
    add(g, "Oil Detail", Brush { size: 18.0, ..oil(bristle(BristleShape::RoundPoint, 45.0, 130.0, 70.0, 40.0)) });
    add(
        g,
        "Oil Mixer",
        Brush {
            size: 54.0,
            spacing: 4.0,
            flow: 80.0,
            tip: sampled(vec![hairs_tip(96, 16, 240, 1.0)]),
            mixer: Mixer { enabled: true, wet: 60.0, load: 70.0, mix: 55.0 },
            shape: turn(size_pen(60.0), Control::Direction, 0.0),
            ..d()
        },
    );
    add(
        g,
        "Palette Knife",
        Brush {
            size: 70.0,
            spacing: 2.0,
            flow: 75.0,
            roundness: 12.0,
            angle: 90.0,
            tip: Tip::Round { hardness: 92.0 },
            mixer: Mixer { enabled: true, wet: 80.0, load: 40.0, mix: 60.0 },
            shape: turn(ShapeDynamics::default(), Control::Direction, 0.0),
            ..d()
        },
    );

    let g = "Watercolor";
    add(
        g,
        "Watercolor Wash",
        Brush {
            opacity: 45.0,
            spacing: 8.0,
            wet_edges: true,
            texture: texture("Watercolor Paper", 100.0, 30.0, T::Multiply, false),
            shape: size_pen(60.0),
            ..Brush::round(70.0, 75.0)
        },
    );
    add(
        g,
        "Watercolor Round",
        Brush {
            opacity: 55.0,
            spacing: 5.0,
            wet_edges: true,
            shape: size_pen(5.0),
            smoothing: smooth(10.0),
            texture: texture("Watercolor Paper", 80.0, 25.0, T::Multiply, false),
            ..Brush::round(36.0, 85.0)
        },
    );
    add(
        g,
        "Watercolor Dry",
        Brush {
            size: 48.0,
            opacity: 60.0,
            spacing: 4.0,
            wet_edges: true,
            tip: sampled(vec![hairs_tip(96, 26, 130, 0.9)]),
            shape: turn(size_pen(60.0), Control::Direction, 0.0),
            texture: texture("Watercolor Paper", 110.0, 70.0, T::Subtract, false),
            ..d()
        },
    );
    add(
        g,
        "Watercolor Bloom",
        Brush {
            size: 90.0,
            opacity: 40.0,
            spacing: 35.0,
            flow: 60.0,
            wet_edges: true,
            tip: sampled(vec![sponge_tip(5), sponge_tip(6)]),
            shape: turn(ShapeDynamics { size: Dynamic::random(45.0), ..ShapeDynamics::default() }, Control::Off, 100.0),
            scatter: spread(20.0, 2),
            ..d()
        },
    );
    add(
        g,
        "Gouache",
        Brush {
            size: 40.0,
            spacing: 5.0,
            opacity: 95.0,
            tip: sampled(vec![grain_tip(96, 44, 10, 0.86, 0.06)]),
            shape: turn(size_pen(55.0), Control::Direction, 0.0),
            texture: texture("Canvas", 80.0, 22.0, T::Multiply, false),
            ..d()
        },
    );

    let g = "Airbrush and Spray";
    add(g, "Airbrush Soft", Brush { spacing: 6.0, flow: 8.0, build_up: true, transfer: flow_pen(0.0), ..Brush::round(110.0, 0.0) });
    add(g, "Airbrush Fine", Brush { spacing: 6.0, flow: 16.0, build_up: true, transfer: flow_pen(0.0), ..Brush::round(28.0, 10.0) });
    add(
        g,
        "Spray Can",
        Brush {
            size: 80.0,
            spacing: 8.0,
            flow: 45.0,
            build_up: true,
            tip: sampled(vec![drops_tip(160, 7, 260, 1.6, 0.8), drops_tip(160, 8, 260, 1.6, 0.8)]),
            shape: turn(ShapeDynamics::default(), Control::Off, 100.0),
            ..d()
        },
    );
    add(
        g,
        "Fine Mist",
        Brush {
            size: 120.0,
            spacing: 12.0,
            flow: 30.0,
            tip: sampled(vec![drops_tip(200, 17, 200, 1.1, 0.6), drops_tip(200, 18, 200, 1.1, 0.6)]),
            shape: turn(ShapeDynamics { size: Dynamic::random(40.0), ..ShapeDynamics::default() }, Control::Off, 100.0),
            ..d()
        },
    );

    let g = "Splatter";
    let any_angle = |jitter| {
        turn(ShapeDynamics { size: Dynamic { jitter, minimum: 15.0, ..Dynamic::default() }, ..ShapeDynamics::default() }, Control::Off, 100.0)
    };
    add(
        g,
        "Ink Splatter",
        Brush {
            size: 90.0,
            spacing: 45.0,
            tip: sampled((0..4).map(|i| drops_tip(192, 50 + i, 46, 22.0, 1.3)).collect()),
            shape: any_angle(70.0),
            scatter: spread(45.0, 2),
            ..d()
        },
    );
    add(g, "Drops", Brush { size: 26.0, spacing: 60.0, shape: any_angle(100.0), scatter: spread(220.0, 3), ..Brush::round(26.0, 100.0) });
    add(
        g,
        "Speckle",
        Brush {
            size: 70.0,
            spacing: 25.0,
            tip: sampled((0..3).map(|i| drops_tip(160, 70 + i, 40, 3.0, 0.6)).collect()),
            shape: any_angle(50.0),
            scatter: spread(40.0, 1),
            ..d()
        },
    );

    let g = "Texture";
    add(
        g,
        "Sponge",
        Brush {
            size: 90.0,
            spacing: 30.0,
            flow: 80.0,
            tip: sampled((0..3).map(|i| sponge_tip(80 + i)).collect()),
            shape: any_angle(25.0),
            transfer: opacity_pen(30.0),
            ..d()
        },
    );
    add(
        g,
        "Canvas Rub",
        Brush {
            spacing: 6.0,
            flow: 60.0,
            texture: texture("Canvas", 150.0, 100.0, T::Subtract, false),
            transfer: opacity_pen(20.0),
            ..Brush::round(80.0, 60.0)
        },
    );
    add(
        g,
        "Grunge",
        Brush {
            size: 110.0,
            spacing: 25.0,
            flow: 70.0,
            tip: sampled(vec![sponge_tip(90), sponge_tip(91)]),
            shape: any_angle(40.0),
            dual: DualBrush {
                enabled: true,
                tip: sampled(vec![drops_tip(160, 95, 120, 8.0, 0.6)]),
                size: 90.0,
                spacing: 30.0,
                scatter: 60.0,
                both_axes: true,
                count: 3,
                mode: T::Multiply,
                ..DualBrush::default()
            },
            ..d()
        },
    );
    add(g, "Concrete", Brush { spacing: 5.0, flow: 80.0, texture: texture("Concrete", 130.0, 90.0, T::Height, false), ..Brush::round(90.0, 40.0) });
    add(
        g,
        "Hatching",
        Brush {
            spacing: 5.0,
            texture: texture("Cross Hatch", 100.0, 100.0, T::Multiply, false),
            transfer: opacity_pen(10.0),
            ..Brush::round(70.0, 80.0)
        },
    );

    let g = "Foliage";
    let nature = ColorDynamics {
        enabled: true,
        foreground_background: Dynamic::random(60.0),
        hue: 6.0,
        saturation: 15.0,
        brightness: 25.0,
        ..ColorDynamics::default()
    };
    add(
        g,
        "Leaves",
        Brush {
            size: 46.0,
            spacing: 45.0,
            tip: sampled(vec![leaves_tip(0)]),
            shape: any_angle(60.0),
            scatter: spread(110.0, 2),
            color: nature,
            ..d()
        },
    );
    add(
        g,
        "Maple Leaves",
        Brush {
            size: 60.0,
            spacing: 60.0,
            tip: sampled(vec![leaves_tip(1)]),
            shape: any_angle(50.0),
            scatter: spread(120.0, 1),
            color: nature,
            ..d()
        },
    );
    add(
        g,
        "Fern",
        Brush {
            size: 90.0,
            spacing: 35.0,
            tip: sampled(vec![leaves_tip(2)]),
            shape: turn(ShapeDynamics { size: Dynamic::random(50.0), ..ShapeDynamics::default() }, Control::Off, 25.0),
            scatter: Scatter { enabled: true, amount: 30.0, ..Scatter::default() },
            color: nature,
            ..d()
        },
    );
    add(
        g,
        "Grass",
        Brush {
            size: 80.0,
            spacing: 14.0,
            tip: sampled((0..4).map(|i| grass_tip(30 + i)).collect()),
            shape: turn(
                ShapeDynamics {
                    size: Dynamic { jitter: 60.0, minimum: 30.0, ..Dynamic::default() },
                    flip_x_jitter: true,
                    ..ShapeDynamics::default()
                },
                Control::Off,
                8.0,
            ),
            scatter: Scatter { enabled: true, amount: 12.0, ..Scatter::default() },
            color: nature,
            ..d()
        },
    );
    add(
        g,
        "Flowers",
        Brush {
            size: 40.0,
            spacing: 80.0,
            tip: sampled(vec![petals_tip(5.0), petals_tip(6.0)]),
            shape: any_angle(60.0),
            scatter: spread(130.0, 1),
            color: ColorDynamics { hue: 18.0, ..nature },
            ..d()
        },
    );
    lib
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_has_valid_brushes_with_unique_names() {
        let lib = built_in();
        assert!(lib.len() >= 40, "{}", lib.len());
        let mut names: Vec<String> = lib.iter().map(|(_, b)| b.name.to_lowercase()).collect();
        for (_, b) in lib.iter() {
            b.validate().unwrap_or_else(|e| panic!("{}: {e}", b.name));
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), lib.len());
        assert!(lib.get("hard round").is_some() && lib.get("missing").is_none());
        assert_eq!(lib.free_name("Chalk"), "Chalk 2");
    }

    #[test]
    fn patterns_repeat_without_seams_and_have_contrast() {
        for n in pattern_names() {
            let p = pattern(n).unwrap();
            let (w, h, d) = (p.width() as usize, p.height() as usize, p.data());
            let diff = |a: usize, b: usize| (d[a] as f32 - d[b] as f32).abs();
            let inside: f32 = (0..h).map(|y| diff(y * w + 100, y * w + 101)).sum::<f32>() / h as f32;
            let seam: f32 = (0..h).map(|y| diff(y * w, y * w + w - 1)).sum::<f32>() / h as f32;
            assert!(seam < inside * 2.5 + 12.0, "{n}: {seam} at the border, {inside} inside");
            let (lo, hi) = (d.iter().min().unwrap(), d.iter().max().unwrap());
            assert!(hi - lo > 100, "{n}: {lo} to {hi}");
        }
    }
}
