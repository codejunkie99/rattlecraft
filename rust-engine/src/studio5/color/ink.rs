//! A press profile from an ink model.
//!
//! The model predicts the color of a halftone print from the colors of the solid inks and
//! their overprints:
//!
//! 1. Tone value increase: a dot on paper looks larger than the dot in the data.
//! 2. Demichel: the area of each overprint is a product of dot areas.
//! 3. Neugebauer with the Yule-Nielsen factor `n = 2`: the mean of `sqrt(XYZ)` over these
//!    areas is `sqrt(XYZ)` of the print. The factor describes the light that moves in the paper.
//!
//! The profile needs the opposite direction: ink for a color. Four inks make most colors in
//! many ways. [`Model::separate`] selects the way with the wanted amount of black, below the
//! limit for the total ink.

use rayon::prelude::*;

use super::gamut::Shell;
use super::icc::{Class, Space};
use super::spaces::{D50, Vec3, lab_f, lab_to_xyz, xyz_d50_to_srgb, xyz_to_lab};
use super::writer::{Table16, Version, Writer, xyz};

/// How much black ink replaces the three color inks in dark and gray colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlackGeneration {
    None,
    Light,
    Medium,
    Heavy,
    Maximum,
}

impl BlackGeneration {
    pub const NAMES: &'static [&'static str] = &["None", "Light", "Medium", "Heavy", "Maximum"];

    pub fn from_index(i: usize) -> Self {
        use BlackGeneration::*;
        [None, Light, Medium, Heavy, Maximum][i.min(4)]
    }

    /// The lightness where black starts, and the exponent of its increase.
    fn shape(self) -> Option<(f64, f64)> {
        match self {
            BlackGeneration::None => None,
            BlackGeneration::Light => Some((55.0, 1.8)),
            BlackGeneration::Medium => Some((80.0, 1.6)),
            BlackGeneration::Heavy => Some((97.0, 1.0)),
            BlackGeneration::Maximum => Some((100.0, 0.0)),
        }
    }
}

/// The data of a press condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Press {
    pub name: String,
    /// Lab (D50) of the paper and of cyan, magenta, yellow, black, magenta + yellow,
    /// cyan + yellow, cyan + magenta, and cyan + magenta + yellow.
    pub solids: [Vec3; 9],
    /// Tone value increase at 50 % for cyan, magenta, yellow and black. 0.13 means that a 50 %
    /// dot looks like 63 %.
    pub gain: [f64; 4],
    /// The largest sum of the four inks. 3.0 is 300 %.
    pub ink_limit: f64,
    pub black_limit: f64,
    pub black: BlackGeneration,
}

impl Press {
    /// Offset printing on coated paper. The colors are the aim values that ISO 12647-2 (2004,
    /// amendment 2007) gives for paper types 1 and 2 on a white backing.
    pub fn coated() -> Press {
        Press {
            name: "RattleCraft Coated 300 %".into(),
            solids: [
                [95.0, 0.0, -2.0],
                [55.0, -37.0, -50.0],
                [48.0, 74.0, -3.0],
                [89.0, -5.0, 93.0],
                [16.0, 0.0, 0.0],
                [47.0, 68.0, 48.0],
                [50.0, -68.0, 25.0],
                [24.0, 17.0, -46.0],
                [23.0, 0.0, 0.0],
            ],
            gain: [0.13, 0.13, 0.13, 0.16],
            ink_limit: 3.0,
            black_limit: 1.0,
            black: BlackGeneration::Medium,
        }
    }

    fn check(&self) -> Result<(), String> {
        let good = self.solids.iter().all(|s| (0.0..=100.0).contains(&s[0]) && s[1].abs() <= 128.0 && s[2].abs() <= 128.0);
        if !good || self.solids[0][0] < 50.0 {
            return Err("The ink colors must be Lab values, and the paper must have a lightness of 50 or more".into());
        }
        if self.solids[1..].iter().any(|s| s[0] > self.solids[0][0] - 2.0) {
            return Err("Each ink must be darker than the paper".into());
        }
        if !self.gain.iter().all(|g| (0.0..=0.24).contains(g)) {
            return Err("The dot gain must be between 0 and 24 %".into());
        }
        if !(1.5..=4.0).contains(&self.ink_limit) || !(0.0..=1.0).contains(&self.black_limit) {
            return Err("The total ink limit must be between 150 and 400 %, and the black limit between 0 and 100 %".into());
        }
        Ok(())
    }
}

/// Light that the surface of the ink reflects. No ink can be darker.
const SURFACE: f64 = 0.009;

/// The preference when a color is outside the gamut: the weights of the differences in
/// lightness, chroma and hue.
#[derive(Clone, Copy)]
struct Preference {
    lightness: f64,
    chroma: f64,
    hue: f64,
}

const COLORIMETRIC: Preference = Preference { lightness: 1.0, chroma: 0.4, hue: 2.0 };
const SATURATED: Preference = Preference { lightness: 0.25, chroma: 1.0, hue: 2.0 };

/// The forward model. Reflectances are relative to the paper.
pub struct Model {
    /// Square roots of XYZ for the 16 overprints. Bit 0 is cyan, 1 magenta, 2 yellow, 3 black.
    root: [Vec3; 16],
    /// Reflectance of each solid ink in the channel where the ink absorbs most.
    solid: [f64; 4],
    gain: [f64; 4],
    limit: f64,
    black_limit: f64,
    black: BlackGeneration,
    /// The darkest neutral color of the press.
    darkest: f64,
}

impl Model {
    pub fn new(press: &Press) -> Result<Model, String> {
        press.check()?;
        let paper = lab_to_xyz(press.solids[0]);
        let relative = |lab: Vec3| -> Vec3 {
            let v = lab_to_xyz(lab);
            [0, 1, 2].map(|j| (v[j] / paper[j]).clamp(1e-4, 1.0))
        };
        // Index of each overprint without black in `solids`.
        const ORDER: [usize; 8] = [0, 1, 2, 7, 3, 6, 5, 8];
        let black = relative(press.solids[4]);
        let mut root = [[1.0; 3]; 16];
        for i in 0..8 {
            let color = relative(press.solids[ORDER[i]]);
            for j in 0..3 {
                let surface = (SURFACE / paper[j]).min(color[j]).min(black[j]);
                // Black is a filter over the other inks. The surface light stays.
                let dark = surface + (color[j] - surface) * (black[j] - surface) / (1.0 - surface);
                root[i][j] = color[j].sqrt();
                root[i + 8][j] = dark.sqrt();
            }
        }
        // Cyan absorbs red light, magenta green light and yellow blue light.
        let solid = [relative(press.solids[1])[0], relative(press.solids[2])[1], relative(press.solids[3])[2], black[1]];
        let mut m = Model {
            root,
            solid,
            gain: press.gain,
            // The values can round up in an 8-bit file, so the limit has a reserve of 2 steps.
            limit: press.ink_limit - 2.0 / 255.0,
            black_limit: press.black_limit,
            black: press.black,
            darkest: 0.0,
        };
        m.darkest = m.lab(m.separate([0.0; 3], COLORIMETRIC).0)[0];
        Ok(m)
    }

    /// The dot area that the Neugebauer equation needs, and its slope. A ramp of one ink then
    /// has exactly the tone value increase of the press condition.
    fn dot(&self, ink: usize, a: f64) -> (f64, f64) {
        let (g, solid) = (4.0 * self.gain[ink], self.solid[ink]);
        let seen = a + g * a * (1.0 - a);
        let light = 1.0 + (solid - 1.0) * seen;
        let k = 1.0 / (1.0 - solid.sqrt());
        let root = light.max(1e-9).sqrt();
        ((1.0 - root) * k, (1.0 - solid) * (1.0 + g * (1.0 - 2.0 * a)) * 0.5 / root * k)
    }

    /// Lab relative to the paper, with the slope for each ink.
    fn lab_and_slopes(&self, ink: [f64; 4]) -> (Vec3, [[f64; 4]; 3]) {
        let dots = [0, 1, 2, 3].map(|i| self.dot(i, ink[i]));
        let mut f = [0.0; 3];
        let mut df = [[0.0; 4]; 3];
        for j in 0..3 {
            let (mut sum, mut slope) = (0.0, [0.0; 4]);
            for (i, root) in self.root.iter().enumerate() {
                let part = [0, 1, 2, 3].map(|k| if i >> k & 1 == 1 { dots[k].0 } else { 1.0 - dots[k].0 });
                let (p01, p23) = (part[0] * part[1], part[2] * part[3]);
                sum += p01 * p23 * root[j];
                let sign = |k: usize| if i >> k & 1 == 1 { root[j] } else { -root[j] };
                slope[0] += sign(0) * part[1] * p23;
                slope[1] += sign(1) * part[0] * p23;
                slope[2] += sign(2) * p01 * part[3];
                slope[3] += sign(3) * p01 * part[2];
            }
            let y = sum * sum;
            f[j] = lab_f(y);
            // The derivative of the cube root, or of the linear part near black.
            let d = if y > 216.0 / 24389.0 { f[j] / (3.0 * y) } else { 841.0 / 108.0 };
            for k in 0..4 {
                df[j][k] = d * 2.0 * sum * slope[k] * dots[k].1;
            }
        }
        let lab = [116.0 * f[1] - 16.0, 500.0 * (f[0] - f[1]), 200.0 * (f[1] - f[2])];
        let mut slopes = [[0.0; 4]; 3];
        for k in 0..4 {
            slopes[0][k] = 116.0 * df[1][k];
            slopes[1][k] = 500.0 * (df[0][k] - df[1][k]);
            slopes[2][k] = 200.0 * (df[1][k] - df[2][k]);
        }
        (lab, slopes)
    }

    /// Lab of the print, relative to the paper.
    pub fn lab(&self, ink: [f64; 4]) -> Vec3 {
        self.lab_and_slopes(ink).0
    }

    /// The black ink that alone gives this lightness.
    fn black_only(&self, l: f64) -> f64 {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..20 {
            let mid = 0.5 * (lo + hi);
            if self.lab([0.0, 0.0, 0.0, mid])[0] > l { lo = mid } else { hi = mid }
        }
        0.5 * (lo + hi)
    }

    fn wanted_black(&self, lab: Vec3) -> f64 {
        let Some((start, power)) = self.black.shape() else { return 0.0 };
        let depth = ((start - lab[0]) / (start - 10.0)).clamp(0.0, 1.0);
        // Saturated colors stay clean: black makes them dull, and one ink is absent there.
        let neutral = 1.0 / (1.0 + (lab[1].hypot(lab[2]) / 45.0).powi(2));
        (self.black_only(lab[0]) * depth.powf(power) * neutral).min(self.black_limit)
    }

    /// The ink for a color, and the difference (CIE 1976) between the color and the print.
    ///
    /// The method is Levenberg-Marquardt with limits. The color has priority over the wanted
    /// amount of black.
    fn separate(&self, target: Vec3, preference: Preference) -> ([f64; 4], f64) {
        const BLACK_WEIGHT: f64 = 0.4;
        const LIMIT_WEIGHT: f64 = 1500.0;
        let chroma = target[1].hypot(target[2]);
        let (cos, sin) = if chroma > 1e-9 { (target[1] / chroma, target[2] / chroma) } else { (1.0, 0.0) };
        // A gray color has no hue, so all directions have the same weight there.
        let far = chroma / (chroma + 12.0);
        let blend = |w: f64| (1.0 + (w - 1.0) * far).sqrt();
        let (wl, wc, wh) = (blend(preference.lightness), blend(preference.chroma), blend(preference.hue));
        let black = self.wanted_black(target);
        let high = [1.0, 1.0, 1.0, self.black_limit];

        let residuals = |x: &[f64; 4]| -> ([f64; 5], [[f64; 4]; 5]) {
            let (lab, d) = self.lab_and_slopes(*x);
            let e = [lab[0] - target[0], lab[1] - target[1], lab[2] - target[2]];
            let over = x.iter().sum::<f64>() - self.limit;
            let r = [
                wl * e[0],
                wc * (e[1] * cos + e[2] * sin),
                wh * (e[2] * cos - e[1] * sin),
                BLACK_WEIGHT * (x[3] - black),
                if over > 0.0 { LIMIT_WEIGHT * over } else { 0.0 },
            ];
            let mut j = [[0.0; 4]; 5];
            for k in 0..4 {
                j[0][k] = wl * d[0][k];
                j[1][k] = wc * (d[1][k] * cos + d[2][k] * sin);
                j[2][k] = wh * (d[2][k] * cos - d[1][k] * sin);
                j[4][k] = if over > 0.0 { LIMIT_WEIGHT } else { 0.0 };
            }
            j[3][3] = BLACK_WEIGHT;
            (r, j)
        };
        let size = |r: &[f64; 5]| r.iter().map(|v| v * v).sum::<f64>();

        // The start: equal parts of the three inks for the lightness, turned to the hue.
        let gray = (1.0 - target[0] / 100.0).clamp(0.02, 0.9) * 0.6;
        let mut x = [
            (gray - 0.004 * target[1] - 0.003 * target[2]).clamp(0.02, 0.9),
            (gray + 0.006 * target[1]).clamp(0.02, 0.9),
            (gray + 0.006 * target[2]).clamp(0.02, 0.9),
            black.clamp(0.0, high[3]),
        ];
        let (mut r, mut j) = residuals(&x);
        let mut cost = size(&r);
        let mut damping = 1.0;
        for _ in 0..60 {
            let mut a = [[0.0; 4]; 4];
            let mut g = [0.0; 4];
            for p in 0..4 {
                g[p] = (0..5).map(|i| j[i][p] * r[i]).sum();
                for q in 0..4 {
                    a[p][q] = (0..5).map(|i| j[i][p] * j[i][q]).sum();
                }
            }
            // An ink at its limit stays there while the slope points to the outside.
            let fixed = [0, 1, 2, 3].map(|k| (x[k] <= 0.0 && g[k] > 0.0) || (x[k] >= high[k] && g[k] < 0.0));
            let mut moved = 0.0;
            let mut better = false;
            for _ in 0..12 {
                let Some(step) = solve(&a, &g, damping, fixed) else { break };
                let next = [0, 1, 2, 3].map(|k| (x[k] - step[k]).clamp(0.0, high[k]));
                let (r2, j2) = residuals(&next);
                let cost2 = size(&r2);
                if cost2 < cost {
                    moved = (0..4).map(|k| (next[k] - x[k]).abs()).fold(0.0, f64::max);
                    (x, r, j, cost) = (next, r2, j2, cost2);
                    damping = (damping * 0.2).max(1e-6);
                    better = true;
                    break;
                }
                damping *= 6.0;
            }
            if !better || moved < 2e-6 {
                break;
            }
        }
        // The penalty permits a very small excess. Remove it from the three color inks.
        let over = x.iter().sum::<f64>() - self.limit;
        if over > 0.0 {
            let colors = x[0] + x[1] + x[2];
            for v in &mut x[..3] {
                *v *= ((colors - over) / colors).max(0.0);
            }
        }
        let lab = self.lab(x);
        let error = ((lab[0] - target[0]).powi(2) + (lab[1] - target[1]).powi(2) + (lab[2] - target[2]).powi(2)).sqrt();
        (x, error)
    }
}

/// Solves `(a + damping * I) x = g` for the inks that are not fixed.
fn solve(a: &[[f64; 4]; 4], g: &[f64; 4], damping: f64, fixed: [bool; 4]) -> Option<[f64; 4]> {
    let mut m = [[0.0; 5]; 4];
    for p in 0..4 {
        if fixed[p] {
            m[p][p] = 1.0;
            continue;
        }
        for q in 0..4 {
            m[p][q] = if fixed[q] { 0.0 } else { a[p][q] };
        }
        m[p][p] += damping;
        m[p][4] = g[p];
    }
    // The matrix is symmetric and positive, so the diagonal is a good pivot.
    for p in 0..4 {
        let d = m[p][p];
        if !(d.abs() > 1e-12) {
            return None;
        }
        for q in p + 1..4 {
            let f = m[q][p] / d;
            for c in p..5 {
                m[q][c] -= f * m[p][c];
            }
        }
    }
    let mut x = [0.0; 4];
    for p in (0..4).rev() {
        let rest: f64 = (p + 1..4).map(|q| m[p][q] * x[q]).sum();
        x[p] = (m[p][4] - rest) / m[p][p];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// Moves colors of a typical image (sRGB) into the gamut of the press, so that different
/// colors stay different. This is the perceptual intent.
struct Compressor {
    press: Shell,
    /// The lightness of the darkest print as a fraction of white.
    black: f64,
}

impl Compressor {
    fn new(model: &Model) -> Compressor {
        const N: usize = 13;
        let step = |i: usize| i as f64 / (N - 1) as f64;
        let points: Vec<Vec3> = (0..N.pow(4))
            .into_par_iter()
            .filter_map(|i| {
                let ink = [step(i % N), step(i / N % N), step(i / (N * N) % N), step(i / (N * N * N))];
                (ink.iter().sum::<f64>() <= model.limit).then(|| model.lab(ink))
            })
            .collect();
        Compressor { press: Shell::new(points), black: lab_to_xyz([model.darkest, 0.0, 0.0])[1] }
    }

    /// Scales black to the darkest print. White stays white.
    fn scale_black(&self, lab: Vec3) -> Vec3 {
        let v = lab_to_xyz(lab);
        xyz_to_lab([0, 1, 2].map(|i| D50[i] * self.black + v[i] * (1.0 - self.black)))
    }

    fn apply(&self, lab: Vec3) -> Vec3 {
        /// Colors below this part of the press gamut do not change.
        const KNEE: f64 = 0.75;
        let lab = self.scale_black(lab);
        let d = [lab[0] - 50.0, lab[1], lab[2]];
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let chroma = lab[1].hypot(lab[2]);
        if length < 1e-6 || chroma < 1e-6 {
            return lab;
        }
        let dir = d.map(|v| v / length);
        let press = self.press.radius(dir);
        // The distance to the surface of sRGB in the same direction, after the black scaling.
        let inside = |t: f64| {
            let xyz = lab_to_xyz([50.0 + dir[0] * t, dir[1] * t, dir[2] * t]);
            let v = [0, 1, 2].map(|i| (xyz[i] - D50[i] * self.black) / (1.0 - self.black));
            in_srgb(v)
        };
        let (mut lo, mut hi) = (0.0, 200.0);
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            if inside(mid) { lo = mid } else { hi = mid }
        }
        let (x, source) = (length / press, lo / press);
        if source <= 1.0 || x <= KNEE {
            return lab;
        }
        // From the knee to the surface of the source: slope 1 at the knee, 1 at the end.
        let q = ((source - KNEE) / (1.0 - KNEE) - 1.0) / (source - KNEE);
        let y = KNEE + (x - KNEE) / (1.0 + (x - KNEE) * q);
        // Gray colors do not change, because the press reaches them.
        let strength = (chroma / 20.0).min(1.0);
        let k = 1.0 + (y / x - 1.0) * strength;
        [50.0 + d[0] * k, d[1] * k, d[2] * k]
    }
}

fn in_srgb(xyz_d50: Vec3) -> bool {
    xyz_d50_to_srgb(xyz_d50).iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v))
}

/// Nodes of the table from color to ink, for each axis. Node 16 is the gray axis.
const LAB_NODES: usize = 33;
/// Nodes of the table from ink to color, for each ink.
const INK_NODES: usize = 13;

/// The ICC file for a press condition, with tables for all rendering intents.
pub fn profile(press: &Press) -> Result<Vec<u8>, String> {
    let model = Model::new(press)?;
    let mut w = Writer::new(Version::V2, Class::Output, Space::Cmyk, Space::Lab, &press.name);
    w.tag(b"wtpt", xyz(lab_to_xyz(press.solids[0])));

    // Ink to color. Each table curve holds the dot gain, so the table is smooth.
    let to_color = {
        const SAMPLES: usize = 256;
        let curves: Vec<f32> =
            (0..4).flat_map(|k| (0..SAMPLES).map(move |i| (k, i))).map(|(k, i)| model.dot(k, i as f64 / 255.0).0 as f32).collect();
        // The nominal dot area at each node.
        let nominal: Vec<[f64; 4]> =
            (0..INK_NODES).map(|i| [0, 1, 2, 3].map(|k| nominal_dot(&model, k, i as f64 / (INK_NODES - 1) as f64))).collect();
        let n = INK_NODES;
        let grid: Vec<f32> = (0..n.pow(4))
            .into_par_iter()
            .with_min_len(64)
            .flat_map_iter(|i| {
                let ink = [nominal[i / (n * n * n)][0], nominal[i / (n * n) % n][1], nominal[i / n % n][2], nominal[i % n][3]];
                encode_lab(model.lab(ink))
            })
            .collect();
        let out = [0.0, 1.0].repeat(3);
        Table16 { inputs: 4, outputs: 3, nodes: n, input_curves: &curves, grid: &grid, output_curves: &out }.data()
    };
    for sig in [b"A2B0", b"A2B1", b"A2B2"] {
        w.tag(sig, to_color.clone());
    }

    // Color to ink.
    let compressor = Compressor::new(&model);
    let table = |f: &(dyn Fn(Vec3) -> ([f64; 4], f64) + Sync)| -> Vec<([f64; 4], f64)> {
        let n = LAB_NODES;
        (0..n.pow(3))
            .into_par_iter()
            .with_min_len(64)
            .map(|i| {
                let axis = |i: usize| 256.0 * i as f64 / (n - 1) as f64 - 128.0;
                f([100.0 * (i / (n * n)) as f64 / (n - 1) as f64, axis(i / n % n), axis(i % n)])
            })
            .collect()
    };
    let perceptual = table(&|lab| model.separate(compressor.apply(lab), COLORIMETRIC));
    let relative = table(&|lab| model.separate(lab, COLORIMETRIC));
    let saturation = table(&|lab| model.separate(compressor.scale_black(lab), SATURATED));
    let curves = lab_input_curves();
    let from_color = |outputs: usize, grid: Vec<f32>| {
        let out = [0.0, 1.0].repeat(outputs);
        Table16 { inputs: 3, outputs, nodes: LAB_NODES, input_curves: &curves, grid: &grid, output_curves: &out }.data()
    };
    for (sig, t) in [(b"B2A0", &perceptual), (b"B2A1", &relative), (b"B2A2", &saturation)] {
        w.tag(sig, from_color(4, t.iter().flat_map(|v| v.0).map(|v| v as f32).collect()));
    }
    // 0 in the gamut, and more than 0 outside of it.
    w.tag(b"gamt", from_color(1, relative.iter().map(|v| ((v.1 - 1.0) / 100.0).clamp(0.0, 1.0) as f32).collect()));
    Ok(w.finish())
}

/// The inverse of [`Model::dot`].
fn nominal_dot(model: &Model, ink: usize, dot: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, 1.0);
    if dot >= 1.0 {
        return 1.0;
    }
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if model.dot(ink, mid).0 < dot { lo = mid } else { hi = mid }
    }
    if dot <= 0.0 { 0.0 } else { 0.5 * (lo + hi) }
}

/// The 16-bit encoding of Lab in version 2: 100 is 0xff00, and 0 on the color axes is 0x8000.
fn encode_lab(lab: Vec3) -> [f32; 3] {
    let k = 256.0 / 65535.0;
    [(lab[0] * 652.8 / 65535.0) as f32, ((lab[1] + 128.0) * k) as f32, ((lab[2] + 128.0) * k) as f32]
}

/// Curves that put white exactly on the last node of the lightness axis. White is 0xff00, and
/// this is sample 256 of 258, because 0xff00 / 0xffff = 256 / 257.
fn lab_input_curves() -> Vec<f32> {
    let lightness = (0..258).map(|i| (i as f64 / 256.0).min(1.0) as f32);
    let axis = || (0..258).map(|i| (i as f64 / 257.0) as f32);
    lightness.chain(axis()).chain(axis()).collect()
}
