//! The color functions of the Camera Raw filter: white balance, calibration, color mixer, point
//! colors, vibrance, color grading and defringe.
//!
//! The pixel functions work on blocks with a fixed length, so the compiler can use vector
//! instructions. They use Oklab, in which a change of the hue keeps the lightness.

use super::params::{DevelopParams, Profile};
use crate::studio5::photo::color::{
    D65, SPACES, SRGB_PRIMARIES, Xy, adapt, rgb_to_xyz, srgb8_to_oklab, temperature_to_xy, xy_to_temperature, xyz_to_xy,
};
use crate::studio5::photo::fastmath::{atan2, exp2, smoothstep};
use crate::studio5::photo::linalg::Mat3;

/// Pixels of one block.
pub const BLOCK: usize = 256;
pub type Line = [f32; BLOCK];

/// The slider range of the temperature in reciprocal megakelvin.
const MIRED_RANGE: f64 = 90.0;
/// The slider range of the tint in units of the DNG tint scale.
const TINT_RANGE: f64 = 70.0;

/// The light source that the sliders describe, for an image with the white point D65.
pub fn scene_white(temperature: f32, tint: f32) -> Xy {
    let (kelvin, base) = xy_to_temperature(D65);
    let mired = 1e6 / kelvin - temperature as f64 / 100.0 * MIRED_RANGE;
    temperature_to_xy(1e6 / mired, base + tint as f64 / 100.0 * TINT_RANGE)
}

/// The sliders for a light source. This is the reverse function of [`scene_white`].
pub fn sliders_for_white(white: Xy) -> (f32, f32) {
    let (k0, t0) = xy_to_temperature(D65);
    let (k, t) = xy_to_temperature(white);
    let temperature = (1e6 / k0 - 1e6 / k) / MIRED_RANGE * 100.0;
    let tint = (t - t0) / TINT_RANGE * 100.0;
    (temperature.clamp(-100.0, 100.0) as f32, tint.clamp(-100.0, 100.0) as f32)
}

/// The sliders that make a color of the working space neutral.
pub fn sliders_for_neutral(rgb: [f64; 3]) -> (f32, f32) {
    sliders_for_white(xyz_to_xy(SPACES.work_to_xyz.vec(rgb.map(|v| v.max(1e-6)))))
}

/// The matrix of the white balance sliders in the working space.
pub fn white_balance(temperature: f32, tint: f32) -> Mat3 {
    if temperature == 0.0 && tint == 0.0 {
        return Mat3::IDENTITY;
    }
    let m = adapt(scene_white(temperature, tint), D65);
    SPACES.xyz_to_work.mul(&m).mul(&SPACES.work_to_xyz)
}

/// The change of the three channels in stops for a white balance slider at 100. Local masks use
/// it, because the logarithm of the change is almost proportional to the slider.
pub fn white_balance_stops(temperature: f32, tint: f32) -> [f32; 3] {
    let m = white_balance(temperature, tint);
    let v = m.vec([1.0; 3]);
    let l = SPACES.luma;
    let y = v[0] * l[0] as f64 + v[1] * l[1] as f64 + v[2] * l[2] as f64;
    v.map(|c| (c / y).max(1e-3).log2() as f32)
}

/// The matrix of the camera calibration sliders in the working space. It turns and moves the
/// three primary colors around white, so gray stays gray.
pub fn calibration(p: &DevelopParams) -> Mat3 {
    let sliders = [
        (p.calibration_red_hue, p.calibration_red_saturation),
        (p.calibration_green_hue, p.calibration_green_saturation),
        (p.calibration_blue_hue, p.calibration_blue_saturation),
    ];
    if sliders == [(0.0, 0.0); 3] {
        return Mat3::IDENTITY;
    }
    // CIE 1976 coordinates have more uniform distances than x and y.
    let to_uv = |p: Xy| {
        let d = -2.0 * p.0 + 12.0 * p.1 + 3.0;
        (4.0 * p.0 / d, 9.0 * p.1 / d)
    };
    let to_xy = |p: Xy| {
        let d = 6.0 * p.0 - 16.0 * p.1 + 12.0;
        (9.0 * p.0 / d, 4.0 * p.1 / d)
    };
    let w = to_uv(D65);
    let mut prim = SRGB_PRIMARIES;
    for (q, (hue, sat)) in prim.iter_mut().zip(sliders) {
        let u = to_uv(*q);
        // A positive hue moves red to yellow, green to cyan and blue to magenta.
        let (s, c) = (hue as f64 / 100.0 * 0.4).sin_cos();
        let k = 1.0 + sat as f64 / 100.0 * if sat > 0.0 { 0.25 } else { 0.6 };
        let (x, y) = ((u.0 - w.0) * k, (u.1 - w.1) * k);
        *q = to_xy((w.0 + x * c - y * s, w.1 + x * s + y * c));
    }
    let from_srgb = SPACES.xyz_to_work.mul(&rgb_to_xyz(prim, D65));
    let to_srgb = rgb_to_xyz(SRGB_PRIMARIES, D65).inverse().unwrap_or(Mat3::IDENTITY).mul(&SPACES.work_to_xyz);
    from_srgb.mul(&to_srgb)
}

/// The Oklab hue in radians of a pure color with an HSV hue in degrees.
pub fn hue_angle(hsv: f32) -> f32 {
    let h = hsv.rem_euclid(360.0) / 60.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let c = match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    };
    let lab = srgb8_to_oklab(c.map(|v: f32| (v * 255.0).round() as u8));
    lab[2].atan2(lab[1])
}

/// The HSV hues of the 8 colors of the mixer, from red to magenta.
const MIXER_HUES: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0];
const HUE_STEPS: usize = 512;

/// One entry of the hue table.
/// 0 and 1: rotation with the saturation gain. 2: brightness in stops. 3: gray mixer in stops.
/// 4: protection of skin colors from vibrance. 5: strength of the defringe function.
type HueEntry = [f32; 8];

struct PointTarget {
    lab: [f32; 3],
    angle: f32,
    saturation: f32,
    stops: f32,
    /// Distance at which the effect ends.
    outer: f32,
}

struct Wheels {
    pivot: f32,
    width: f32,
    /// Shadows, midtones, highlights, global: change of a, change of b, stops.
    w: [[f32; 3]; 4],
}

/// Changes per pixel that come from the global sliders and the local masks, for one block.
pub struct ColorLines {
    pub vibrance: Line,
    pub saturation: Line,
    /// Rotation of the hue in radians.
    pub hue: Line,
    /// Color overlay.
    pub tint_a: Line,
    pub tint_b: Line,
    /// Strength of the edges for the defringe function, 0..1.
    pub edge: Line,
}

impl ColorLines {
    pub fn new() -> Self {
        let z = [0.0; BLOCK];
        Self { vibrance: z, saturation: z, hue: z, tint_a: z, tint_b: z, edge: z }
    }
}

/// The tables and constants of the color functions for one set of parameters.
pub struct ColorOps {
    table: Option<Vec<HueEntry>>,
    points: Vec<PointTarget>,
    wheels: Option<Wheels>,
    mono: bool,
    shadow_tint: f32,
    /// The masks turn the hue or add a color.
    pub local_hue: bool,
    pub local_tint: bool,
    saturate: bool,
    pub defringe: bool,
}

/// The direction of a color wheel hue with the chroma of a slider at 100.
pub fn wheel_vector(hue: f32, saturation: f32) -> [f32; 2] {
    let (s, c) = hue_angle(hue).sin_cos();
    let k = saturation / 100.0 * 0.12;
    [c * k, s * k]
}

impl ColorOps {
    pub fn new(p: &DevelopParams) -> Self {
        let mixer = p.mixer();
        let mono = p.profile == Profile::Monochrome;
        let locals = || p.masks.iter().filter(|m| m.has_effect()).map(|m| m.adjust);
        let saturate = p.vibrance != 0.0 || p.saturation != 0.0 || locals().any(|a| a.vibrance != 0.0 || a.saturation != 0.0);
        let defringe = p.defringe_purple > 0.0 || p.defringe_green > 0.0;
        let mixed = mixer.iter().any(|m| (m.0, m.1, m.2) != (0.0, 0.0, 0.0)) || (mono && mixer.iter().any(|m| m.3 != 0.0));
        let vib = p.vibrance != 0.0 || locals().any(|a| a.vibrance != 0.0);
        let table = (mixed || vib || defringe).then(|| hue_table(p, &mixer));
        let points = p
            .point_colors
            .iter()
            .map(|c| PointTarget {
                lab: srgb8_to_oklab(c.color),
                angle: c.hue.to_radians(),
                saturation: c.saturation / 100.0,
                stops: c.luminance / 100.0 * 1.2,
                outer: 0.03 + c.range / 100.0 * 0.22,
            })
            .collect();
        let wheel = |h: f32, s: f32, l: f32| {
            let v = wheel_vector(h, s);
            [v[0], v[1], l / 100.0]
        };
        let wheels = p.has_grading().then(|| Wheels {
            // A positive balance gives the highlights more of the image.
            pivot: 0.56 - p.grade_balance / 100.0 * 0.28,
            width: 0.12 + p.grade_blending / 100.0 * 0.40,
            w: [
                wheel(p.grade_shadows_hue, p.grade_shadows_saturation, p.grade_shadows_luminance),
                wheel(p.grade_midtones_hue, p.grade_midtones_saturation, p.grade_midtones_luminance),
                wheel(p.grade_highlights_hue, p.grade_highlights_saturation, p.grade_highlights_luminance),
                wheel(p.grade_global_hue, p.grade_global_saturation, p.grade_global_luminance),
            ],
        });
        Self {
            table,
            points,
            wheels,
            mono,
            shadow_tint: p.calibration_shadow_tint / 100.0 * 0.05,
            local_hue: locals().any(|a| a.hue != 0.0),
            local_tint: locals().any(|a| a.color_saturation > 0.0),
            saturate,
            defringe,
        }
    }

    /// False when the color functions change nothing.
    pub fn active(&self) -> bool {
        self.table.is_some()
            || !self.points.is_empty()
            || self.wheels.is_some()
            || self.mono
            || self.shadow_tint != 0.0
            || self.local_hue
            || self.local_tint
            || self.saturate
    }

    /// Changes one block of Oklab colors: lightness, green-red and blue-yellow.
    pub fn apply(&self, l: &mut Line, a: &mut Line, b: &mut Line, v: &ColorLines) {
        // The changes of the lightness collect here in stops.
        let mut stops = [0.0f32; BLOCK];
        let mut angle = [0.0f32; BLOCK];
        let mut gain = [1.0f32; BLOCK];
        if self.local_hue {
            angle = v.hue;
        }
        for p in &self.points {
            let [l0, a0, b0] = p.lab;
            let (inner, outer) = (p.outer * 0.3, p.outer);
            for i in 0..BLOCK {
                let (dl, da, db) = ((l[i] - l0) * 0.4, a[i] - a0, b[i] - b0);
                let w = 1.0 - smoothstep(inner, outer, (dl * dl + da * da + db * db).sqrt());
                angle[i] += w * p.angle;
                gain[i] *= 1.0 + w * p.saturation;
                stops[i] += w * p.stops;
            }
        }
        if let Some(t) = &self.table {
            self.mix(t, l, a, b, v, &mut stops, &mut gain);
        }
        if self.saturate {
            for i in 0..BLOCK {
                gain[i] *= (1.0 + v.saturation[i]).max(0.0);
            }
        }
        if self.local_hue || !self.points.is_empty() {
            for i in 0..BLOCK {
                let (s, c) = sin_cos(angle[i]);
                (a[i], b[i]) = (a[i] * c - b[i] * s, a[i] * s + b[i] * c);
            }
        }
        if self.mono {
            gain = [0.0; BLOCK];
        }
        for i in 0..BLOCK {
            // The same factor for all three values keeps the hue and the saturation.
            let k = exp2(stops[i] * (1.0 / 3.0));
            l[i] *= k;
            a[i] *= k * gain[i];
            b[i] *= k * gain[i];
        }
        if let Some(w) = &self.wheels {
            let g = w.w[3];
            for i in 0..BLOCK {
                let x = l[i];
                let hi = smoothstep(w.pivot - w.width, w.pivot + w.width, x);
                let lo = 1.0 - hi;
                let mid = 4.0 * hi * lo;
                // Black and white stay neutral.
                let keep = smoothstep(0.0, 0.3, x) * (1.0 - smoothstep(0.93, 1.0, x));
                let k = exp2((lo * w.w[0][2] + mid * w.w[1][2] + hi * w.w[2][2] + g[2]) * (1.0 / 3.0));
                l[i] = x * k;
                a[i] = a[i] * k + keep * (lo * w.w[0][0] + mid * w.w[1][0] + hi * w.w[2][0] + g[0]);
                b[i] = b[i] * k + keep * (lo * w.w[0][1] + mid * w.w[1][1] + hi * w.w[2][1] + g[1]);
            }
        }
        if self.shadow_tint != 0.0 && !self.mono {
            for i in 0..BLOCK {
                let w = (1.0 - smoothstep(0.1, 0.6, l[i])) * smoothstep(0.0, 0.2, l[i]);
                a[i] += self.shadow_tint * w;
                b[i] -= self.shadow_tint * w * 0.5;
            }
        }
        if self.local_tint {
            for i in 0..BLOCK {
                let keep = smoothstep(0.0, 0.3, l[i]) * (1.0 - smoothstep(0.93, 1.0, l[i]));
                a[i] += keep * v.tint_a[i];
                b[i] += keep * v.tint_b[i];
            }
        }
    }

    /// The functions that depend on the hue of a pixel.
    #[allow(clippy::too_many_arguments)]
    fn mix(&self, t: &[HueEntry], l: &Line, a: &mut Line, b: &mut Line, v: &ColorLines, stops: &mut Line, gain: &mut Line) {
        let mut pos = [0.0f32; BLOCK];
        for i in 0..BLOCK {
            let h = atan2(b[i], a[i]) * (1.0 / std::f32::consts::TAU);
            pos[i] = ((h + 0.5) * HUE_STEPS as f32).clamp(0.0, HUE_STEPS as f32);
        }
        for i in 0..BLOCK {
            let k = pos[i] as usize;
            let f = pos[i] - k as f32;
            let (e0, e1) = (&t[k], &t[k + 1]);
            let e: HueEntry = std::array::from_fn(|j| e0[j] + (e1[j] - e0[j]) * f);
            let (x, y) = (a[i], b[i]);
            let c = (x * x + y * y).sqrt();
            let s = c / l[i].max(0.02);
            // Almost neutral pixels have no reliable hue, so noise in gray areas stays small.
            let w = s * s / (s * s + 0.0025);
            stops[i] += w * if self.mono { e[2] + e[3] } else { e[2] };
            let vib = v.vibrance[i];
            let r = s * if vib > 0.0 { 1.0 / 0.17 } else { 1.0 / 0.4 };
            let strength = if vib > 0.0 { e[4] } else { 0.8 };
            gain[i] *= (1.0 + vib * strength / (1.0 + r * r)).max(0.0) * (1.0 - e[5] * v.edge[i]);
            a[i] = x * e[0] - y * e[1];
            b[i] = x * e[1] + y * e[0];
        }
    }
}

/// Sine and cosine of an angle between -2 pi and 2 pi, with an error below 1e-4.
#[inline(always)]
fn sin_cos(x: f32) -> (f32, f32) {
    // The series is exact enough for a quarter of the angle. Two double-angle steps follow.
    let q = x * 0.25;
    let z = q * q;
    let mut s = q * (1.0 - z * (1.0 / 6.0 - z * (1.0 / 120.0 - z * (1.0 / 5040.0 - z * (1.0 / 362_880.0)))));
    let mut c = 1.0 - z * (0.5 - z * (1.0 / 24.0 - z * (1.0 / 720.0 - z * (1.0 / 40_320.0 - z * (1.0 / 3_628_800.0)))));
    for _ in 0..2 {
        (s, c) = (2.0 * s * c, 1.0 - 2.0 * s * s);
    }
    (s, c)
}

fn hue_table(p: &DevelopParams, mixer: &[(f32, f32, f32, f32); 8]) -> Vec<HueEntry> {
    use std::f32::consts::{PI, TAU};
    // The centers increase from red to magenta when red is the start.
    let red = hue_angle(MIXER_HUES[0]);
    let center: Vec<f32> = MIXER_HUES.iter().map(|h| (hue_angle(*h) - red).rem_euclid(TAU)).collect();
    let skin = hue_angle(24.0);
    let near = |h: f32, target: f32, width: f32| {
        let d = (h - target + PI).rem_euclid(TAU) - PI;
        1.0 - smoothstep(width * 0.4, width, d.abs())
    };
    let fringes = [(p.defringe_purple, p.defringe_purple_hue), (p.defringe_green, p.defringe_green_hue)];
    let fringe = fringes.map(|(amount, hue)| (amount / 20.0, hue_angle(hue)));
    let entry = |i: usize| {
        let h = (i as f32 / HUE_STEPS as f32 - 0.5) * TAU;
        let r = (h - red).rem_euclid(TAU);
        let k = (0..8).rev().find(|&k| center[k] <= r).unwrap_or(0);
        let next = (k + 1) % 8;
        let gap = if next == 0 { TAU - center[k] } else { center[next] - center[k] };
        let t = smoothstep(0.0, 1.0, (r - center[k]) / gap);
        let mix = |f: &dyn Fn(usize) -> f32| f(k) * (1.0 - t) + f(next) * t;
        // The hue slider moves a color most of the way to the next color.
        let shift = mix(&|j| {
            let v = mixer[j].0 / 100.0;
            let to_next = if j == 7 { TAU - center[7] } else { center[j + 1] - center[j] };
            let to_last = if j == 0 { TAU - center[7] } else { center[j] - center[j - 1] };
            v * 0.8 * if v > 0.0 { to_next } else { to_last }
        });
        let sat = mix(&|j| (1.0 + mixer[j].1 / 100.0).max(0.0));
        let (s, c) = shift.sin_cos();
        [
            c * sat,
            s * sat,
            mix(&|j| mixer[j].2 / 100.0 * 1.3),
            mix(&|j| mixer[j].3 / 100.0 * 1.8),
            0.9 - 0.45 * near(h, skin, 0.6),
            fringe.iter().map(|f| f.0 * near(h, f.1, 0.9)).fold(0.0, f32::max).min(1.0),
            0.0,
            0.0,
        ]
    };
    // One more entry lets the last position read its right neighbor.
    (0..=HUE_STEPS + 1).map(|i| entry(i.min(HUE_STEPS))).collect()
}

/// Moves a color of linear sRGB into the display range. The color moves to the gray with the same
/// luminance, so the hue and the details stay. A color inside the range does not change.
#[inline(always)]
pub fn fit_gamut(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let y = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let up = (1.0 - y) / (hi.max(1.0) - y + 1e-9);
    let down = y / (y - lo.min(0.0) + 1e-9);
    // Without the comparison, rounding would change the colors inside the range.
    let t = if hi > 1.0 || lo < 0.0 { up.min(down) } else { 1.0 };
    let f = |c: f32| (y + (c - y) * t).clamp(0.0, 1.0);
    (f(r), f(g), f(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::color::{mul3, oklab_to_lms, srgb_encode};
    use crate::studio5::photo::develop::params::PointColor;

    /// Runs the color functions on one sRGB color and returns sRGB values 0..255.
    fn run(p: &DevelopParams, c: [u8; 3]) -> [f32; 3] {
        let ops = ColorOps::new(p);
        let lab = srgb8_to_oklab(c);
        let (mut l, mut a, mut b) = ([lab[0]; BLOCK], [lab[1]; BLOCK], [lab[2]; BLOCK]);
        let mut v = ColorLines::new();
        v.vibrance = [p.vibrance / 100.0; BLOCK];
        v.saturation = [p.saturation / 100.0; BLOCK];
        v.edge = [1.0; BLOCK];
        ops.apply(&mut l, &mut a, &mut b, &v);
        assert!(l.iter().all(|x| *x == l[0]));
        let rgb = mul3(&SPACES.work_to_srgb, mul3(&SPACES.lms_to_work, oklab_to_lms([l[7], a[7], b[7]])));
        let (r, g, b) = fit_gamut(rgb[0], rgb[1], rgb[2]);
        [r, g, b].map(|v| srgb_encode(v as f64) as f32 * 255.0)
    }

    fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
    }

    #[test]
    fn neutral_functions_do_nothing() {
        assert!(!ColorOps::new(&DevelopParams::default()).active());
        for c in [[255, 0, 0], [12, 200, 90], [128, 128, 128], [0, 0, 0], [255, 255, 255]] {
            assert!(close(run(&DevelopParams::default(), c), c.map(|v| v as f32), 0.05), "{c:?}");
        }
    }

    #[test]
    fn a_warm_temperature_adds_yellow_and_the_picker_finds_the_sliders() {
        let warm = white_balance(60.0, 0.0).vec([1.0; 3]);
        assert!(warm[0] > 1.05 && warm[2] < 0.8, "{warm:?}");
        let magenta = white_balance(0.0, 60.0).vec([1.0; 3]);
        assert!(magenta[1] < magenta[0] && magenta[1] < magenta[2], "{magenta:?}");
        for (t, g) in [(40.0f32, -20.0f32), (-70.0, 35.0), (0.0, 0.0), (95.0, 80.0)] {
            // An object that is neutral after the correction had this color before it.
            let c = white_balance(t, g).inverse().unwrap().vec([0.4; 3]);
            let (t2, g2) = sliders_for_neutral(c);
            assert!((t - t2).abs() < 0.8 && (g - g2).abs() < 0.8, "{t} {g} -> {t2} {g2}");
        }
        let k = white_balance_stops(100.0, 0.0);
        assert!(k[0] > 0.0 && k[2] < -0.3);
    }

    #[test]
    fn calibration_keeps_gray_and_moves_the_primaries() {
        let p = DevelopParams { calibration_red_hue: 100.0, calibration_blue_saturation: -60.0, ..Default::default() };
        let m = calibration(&p);
        assert!(m.vec([0.5; 3]).iter().all(|v| (v - 0.5).abs() < 1e-6));
        let red = SPACES.work_to_srgb;
        let of = |c: [f32; 3]| {
            let w = mul3(&SPACES.srgb_to_work, c);
            mul3(&red, m.vec(w.map(|v| v as f64)).map(|v| v as f32))
        };
        assert!(of([1.0, 0.0, 0.0])[1] > 0.02, "red moves to orange: {:?}", of([1.0, 0.0, 0.0]));
        assert!(of([0.0, 0.0, 1.0])[1] > 0.0, "blue loses saturation");
        assert_eq!(calibration(&DevelopParams::default()), Mat3::IDENTITY);
    }

    #[test]
    fn the_mixer_changes_only_its_color() {
        let blue = [40u8, 60, 220];
        let orange = [230u8, 130, 40];
        let p = DevelopParams { saturation_blue: -100.0, ..Default::default() };
        let v = run(&p, blue);
        assert!((v[0] - v[2]).abs() < 25.0, "{v:?}");
        assert!(close(run(&p, orange), orange.map(f32::from), 0.1));
        let p = DevelopParams { luminance_orange: 60.0, ..Default::default() };
        assert!(run(&p, orange)[1] > 150.0 && close(run(&p, blue), blue.map(f32::from), 0.1));
        // Gray has no hue, so no mixer slider can change it.
        let p = DevelopParams { luminance_red: 100.0, hue_red: 100.0, saturation_green: 100.0, ..Default::default() };
        assert!(close(run(&p, [128, 128, 128]), [128.0; 3], 0.1));
        // The hue of red moves to orange or to magenta.
        let up = run(&DevelopParams { hue_red: 80.0, ..Default::default() }, [220, 40, 40]);
        let down = run(&DevelopParams { hue_red: -80.0, ..Default::default() }, [220, 40, 40]);
        assert!(up[1] > 60.0 && up[2] < 30.0 && down[2] > 100.0, "{up:?} {down:?}");
    }

    #[test]
    fn saturation_and_vibrance_have_their_own_character() {
        let sat = |s: f32, c| run(&DevelopParams { saturation: s, ..Default::default() }, c);
        let v = sat(-100.0, [200, 80, 90]);
        assert!((v[0] - v[1]).abs() < 0.3 && (v[1] - v[2]).abs() < 0.3, "{v:?}");
        let vib = |s: f32, c| run(&DevelopParams { vibrance: s, ..Default::default() }, c);
        let spread = |c: [f32; 3]| c.iter().fold(0.0f32, |m, v| m.max(*v)) - c.iter().fold(255.0f32, |m, v| m.min(*v));
        let pale = spread(vib(100.0, [110, 120, 150])) / 40.0;
        let strong = spread(vib(100.0, [40, 60, 200])) / 160.0;
        let skin = spread(vib(100.0, [205, 165, 145])) / 60.0;
        assert!(pale > 1.5 && strong < 1.15 && skin < pale, "{pale} {strong} {skin}");
    }

    #[test]
    fn grading_tints_the_range_of_each_wheel() {
        let p = DevelopParams { grade_shadows_hue: 240.0, grade_shadows_saturation: 80.0, grade_blending: 20.0, ..Default::default() };
        let dark = run(&p, [60, 60, 60]);
        assert!(dark[2] > dark[0] + 12.0, "{dark:?}");
        assert!(close(run(&p, [220, 220, 220]), [220.0; 3], 0.6));
        for c in [[0u8; 3], [255; 3]] {
            assert!(close(run(&p, c), c.map(f32::from), 0.3));
        }
        let p = DevelopParams { profile: Profile::Monochrome, gray_blue: -80.0, ..Default::default() };
        let (sky, red) = (run(&p, [60, 110, 220]), run(&p, [200, 60, 50]));
        assert!((sky[0] - sky[2]).abs() < 0.3 && sky[0] < 90.0 && red[0] > 90.0, "{sky:?} {red:?}");
    }

    #[test]
    fn a_point_color_changes_similar_colors_only() {
        let p = DevelopParams {
            point_colors: vec![PointColor { color: [200, 60, 60], hue: 40.0, saturation: 0.0, luminance: 0.0, range: 30.0 }],
            ..Default::default()
        };
        let v = run(&p, [200, 60, 60]);
        assert!(v[1] > 90.0 && v[2] < 40.0, "{v:?}");
        assert!(close(run(&p, [60, 60, 200]), [60.0, 60.0, 200.0], 0.1));
    }

    #[test]
    fn the_gamut_function_keeps_the_luminance() {
        for c in [[1.4f32, 0.2, 0.1], [-0.1, 0.5, 0.2], [0.0, 0.0, 2.0], [1.0, 0.0, 0.0], [0.3, 0.3, 0.3]] {
            let (r, g, b) = fit_gamut(c[0], c[1], c[2]);
            let y = |r: f32, g: f32, b: f32| 0.2126 * r + 0.7152 * g + 0.0722 * b;
            assert!((y(r, g, b) - y(c[0], c[1], c[2])).abs() < 1e-3, "{c:?}");
            assert!([r, g, b].iter().all(|v| (0.0..=1.0).contains(v)));
        }
        assert_eq!(fit_gamut(5.0, 4.0, 3.0), (1.0, 1.0, 1.0));
        assert_eq!(fit_gamut(1.0, 0.0, 0.25), (1.0, 0.0, 0.25));
    }

    #[test]
    fn the_series_for_sine_and_cosine_are_exact_enough() {
        for i in -400..=400 {
            let x = i as f32 * 0.0157;
            let (s, c) = sin_cos(x);
            assert!((s - x.sin()).abs() < 1e-4 && (c - x.cos()).abs() < 1e-4, "{x}");
        }
    }
}
