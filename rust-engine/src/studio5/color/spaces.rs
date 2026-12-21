//! Color space conversions and color helpers for other areas and for the UI.
//!
//! RGB values are in 0..1 and use the sRGB primaries unless a name says otherwise. XYZ has
//! Y = 1 for white. Lab and LCH use the white point D50, as ICC profiles and Photoshop do.
//! Oklab uses D65 by definition. Hue angles are in degrees from 0 to 360.

pub type Vec3 = [f64; 3];
pub type Mat3 = [[f64; 3]; 3];

/// White of the ICC profile connection space.
pub const D50: Vec3 = [0.9642, 1.0, 0.8249];
/// CIE D65 from the chromaticity 0.3127, 0.3290 that sRGB defines.
pub const D65: Vec3 = [0.3127 / 0.3290, 1.0, (1.0 - 0.3127 - 0.3290) / 0.3290];

pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

pub fn mul(m: &Mat3, v: Vec3) -> Vec3 {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// The matrix that applies `b` first and then `a`.
pub fn mat_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

/// Returns `None` for a matrix without an inverse.
pub fn invert(m: &Mat3) -> Option<Mat3> {
    let c = |r0: usize, c0: usize, r1: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let (c00, c01, c02) = (c(1, 1, 2, 2), c(1, 2, 2, 0), c(1, 0, 2, 1));
    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let k = 1.0 / det;
    Some([
        [c00 * k, c(2, 1, 0, 2) * k, c(0, 1, 1, 2) * k],
        [c01 * k, c(0, 0, 2, 2) * k, c(0, 2, 1, 0) * k],
        [c02 * k, c(0, 1, 2, 0) * k, c(0, 0, 1, 1) * k],
    ])
}

/// XYZ with Y = 1 from a chromaticity.
pub fn xy_to_xyz(xy: [f64; 2]) -> Vec3 {
    let y = xy[1].max(1e-9);
    [xy[0] / y, 1.0, (1.0 - xy[0] - xy[1]) / y]
}

pub fn xyz_to_xy(v: Vec3) -> [f64; 2] {
    let sum = v[0] + v[1] + v[2];
    if sum.abs() < 1e-12 { [0.0, 0.0] } else { [v[0] / sum, v[1] / sum] }
}

/// The Bradford matrix that adapts colors from one white to another white.
pub fn bradford(from: Vec3, to: Vec3) -> Mat3 {
    const B: Mat3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (f, t) = (mul(&B, from), mul(&B, to));
    let ratio = |i: usize| if f[i].abs() < 1e-9 { 1.0 } else { t[i] / f[i] };
    let scale = [[ratio(0), 0.0, 0.0], [0.0, ratio(1), 0.0], [0.0, 0.0, ratio(2)]];
    match invert(&B) {
        Some(inv) => mat_mul(&inv, &mat_mul(&scale, &B)),
        None => IDENTITY,
    }
}

/// The matrix from linear RGB to XYZ for the primaries and the white of an RGB space.
pub fn rgb_to_xyz_matrix(primaries: [[f64; 2]; 3], white: Vec3) -> Option<Mat3> {
    let (r, g, b) = (xy_to_xyz(primaries[0]), xy_to_xyz(primaries[1]), xy_to_xyz(primaries[2]));
    let m = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
    let s = mul(&invert(&m)?, white);
    Some([
        [m[0][0] * s[0], m[0][1] * s[1], m[0][2] * s[2]],
        [m[1][0] * s[0], m[1][1] * s[1], m[1][2] * s[2]],
        [m[2][0] * s[0], m[2][1] * s[1], m[2][2] * s[2]],
    ])
}

/// The sRGB transfer curve. The curve continues with the opposite sign below 0, so that
/// colors outside the sRGB gamut survive a round trip.
pub fn srgb_to_linear(v: f64) -> f64 {
    let a = v.abs();
    let l = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    l.copysign(v)
}

pub fn linear_to_srgb(v: f64) -> f64 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    e.copysign(v)
}

pub fn map3(v: Vec3, f: impl Fn(f64) -> f64) -> Vec3 {
    [f(v[0]), f(v[1]), f(v[2])]
}

pub fn from_u8(c: [u8; 3]) -> Vec3 {
    [c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0]
}

/// Rounds to 8 bits. Values outside 0..1 clip, and NaN gives 0.
pub fn to_u8(c: Vec3) -> [u8; 3] {
    let q = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [q(c[0]), q(c[1]), q(c[2])]
}

const SRGB_PRIMARIES: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];

struct SrgbMatrices {
    to_xyz_d65: Mat3,
    from_xyz_d65: Mat3,
    to_xyz_d50: Mat3,
    from_xyz_d50: Mat3,
}

static SRGB: std::sync::LazyLock<SrgbMatrices> = std::sync::LazyLock::new(|| {
    let to_xyz_d65 = rgb_to_xyz_matrix(SRGB_PRIMARIES, D65).unwrap_or(IDENTITY);
    let to_xyz_d50 = mat_mul(&bradford(D65, D50), &to_xyz_d65);
    SrgbMatrices {
        from_xyz_d65: invert(&to_xyz_d65).unwrap_or(IDENTITY),
        from_xyz_d50: invert(&to_xyz_d50).unwrap_or(IDENTITY),
        to_xyz_d65,
        to_xyz_d50,
    }
});

/// XYZ with the white D65.
pub fn srgb_to_xyz_d65(rgb: Vec3) -> Vec3 {
    mul(&SRGB.to_xyz_d65, map3(rgb, srgb_to_linear))
}

pub fn xyz_d65_to_srgb(xyz: Vec3) -> Vec3 {
    map3(mul(&SRGB.from_xyz_d65, xyz), linear_to_srgb)
}

/// XYZ with the white D50, adapted with the Bradford method.
pub fn srgb_to_xyz_d50(rgb: Vec3) -> Vec3 {
    mul(&SRGB.to_xyz_d50, map3(rgb, srgb_to_linear))
}

pub fn xyz_d50_to_srgb(xyz: Vec3) -> Vec3 {
    map3(mul(&SRGB.from_xyz_d50, xyz), linear_to_srgb)
}

const LAB_LIMIT: f64 = 24.0 / 116.0;

pub fn lab_f(t: f64) -> f64 {
    if t > LAB_LIMIT * LAB_LIMIT * LAB_LIMIT { t.cbrt() } else { (841.0 / 108.0) * t + 16.0 / 116.0 }
}

pub fn lab_f_inverse(t: f64) -> f64 {
    if t > LAB_LIMIT { t * t * t } else { (108.0 / 841.0) * (t - 16.0 / 116.0) }
}

pub fn xyz_to_lab_white(xyz: Vec3, white: Vec3) -> Vec3 {
    let (x, y, z) = (lab_f(xyz[0] / white[0]), lab_f(xyz[1] / white[1]), lab_f(xyz[2] / white[2]));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

pub fn lab_to_xyz_white(lab: Vec3, white: Vec3) -> Vec3 {
    let y = (lab[0] + 16.0) / 116.0;
    [
        lab_f_inverse(y + lab[1] / 500.0) * white[0],
        lab_f_inverse(y) * white[1],
        lab_f_inverse(y - lab[2] / 200.0) * white[2],
    ]
}

pub fn xyz_to_lab(xyz: Vec3) -> Vec3 {
    xyz_to_lab_white(xyz, D50)
}

pub fn lab_to_xyz(lab: Vec3) -> Vec3 {
    lab_to_xyz_white(lab, D50)
}

pub fn srgb_to_lab(rgb: Vec3) -> Vec3 {
    xyz_to_lab(srgb_to_xyz_d50(rgb))
}

pub fn lab_to_srgb(lab: Vec3) -> Vec3 {
    xyz_d50_to_srgb(lab_to_xyz(lab))
}

/// Lightness, chroma, hue from any opponent space: Lab gives LCH and Oklab gives Oklch.
pub fn to_polar(lab: Vec3) -> Vec3 {
    let c = lab[1].hypot(lab[2]);
    let h = if c < 1e-9 { 0.0 } else { lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0) };
    [lab[0], c, h]
}

pub fn from_polar(lch: Vec3) -> Vec3 {
    let (s, c) = lch[2].to_radians().sin_cos();
    [lch[0], lch[1] * c, lch[1] * s]
}

/// The matrices of Oklab (Ottosson 2020): linear sRGB to cone response, and response to Lab.
const OKLAB_M1: Mat3 = [
    [0.412_221_470_8, 0.536_332_536_3, 0.051_445_992_9],
    [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
    [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
];
const OKLAB_M2: Mat3 = [
    [0.210_454_255_3, 0.793_617_785_0, -0.004_072_046_8],
    [1.977_998_495_1, -2.428_592_205_0, 0.450_593_709_9],
    [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766_0],
];

/// The published inverse matrices are rounded. The calculated ones give an exact round trip.
static OKLAB_INVERSE: std::sync::LazyLock<(Mat3, Mat3)> =
    std::sync::LazyLock::new(|| (invert(&OKLAB_M2).unwrap_or(IDENTITY), invert(&OKLAB_M1).unwrap_or(IDENTITY)));

pub fn linear_to_oklab(rgb: Vec3) -> Vec3 {
    mul(&OKLAB_M2, map3(mul(&OKLAB_M1, rgb), f64::cbrt))
}

pub fn oklab_to_linear(lab: Vec3) -> Vec3 {
    mul(&OKLAB_INVERSE.1, map3(mul(&OKLAB_INVERSE.0, lab), |v| v * v * v))
}

pub fn srgb_to_oklab(rgb: Vec3) -> Vec3 {
    linear_to_oklab(map3(rgb, srgb_to_linear))
}

pub fn oklab_to_srgb(lab: Vec3) -> Vec3 {
    map3(oklab_to_linear(lab), linear_to_srgb)
}

pub fn srgb_to_oklch(rgb: Vec3) -> Vec3 {
    to_polar(srgb_to_oklab(rgb))
}

/// Oklch to sRGB. A color outside the gamut keeps its lightness and hue, and loses chroma
/// until all channels are in 0..1.
pub fn oklch_to_srgb_in_gamut(lch: Vec3) -> Vec3 {
    let l = if lch[0].is_finite() { lch[0].clamp(0.0, 1.0) } else { 0.0 };
    let at = |c: f64| oklab_to_srgb(from_polar([l, c, lch[2]]));
    let fits = |v: Vec3| v.iter().all(|x| (-1e-4..=1.0001).contains(x));
    let c = if lch[1].is_finite() { lch[1].clamp(0.0, 1.0) } else { 0.0 };
    let mut out = at(c);
    if !fits(out) {
        let (mut lo, mut hi) = (0.0, c);
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            if fits(at(mid)) { lo = mid } else { hi = mid }
        }
        out = at(lo);
    }
    map3(out, |x| x.clamp(0.0, 1.0))
}

/// Maximum, minimum and hue in degrees. Gray gives the hue 0.
fn hue_parts(rgb: Vec3) -> (f64, f64, f64) {
    let [r, g, b] = rgb;
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let d = mx - mn;
    let h = if d <= 0.0 {
        0.0
    } else if mx == r {
        60.0 * ((g - b) / d)
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (mx, mn, h.rem_euclid(360.0))
}

/// Hue in degrees, saturation and lightness in 0..1.
pub fn srgb_to_hsl(rgb: Vec3) -> Vec3 {
    let (mx, mn, h) = hue_parts(rgb);
    let l = 0.5 * (mx + mn);
    let range = 1.0 - (2.0 * l - 1.0).abs();
    [h, if range <= 1e-12 { 0.0 } else { (mx - mn) / range }, l]
}

pub fn hsl_to_srgb(hsl: Vec3) -> Vec3 {
    let c = (1.0 - (2.0 * hsl[2] - 1.0).abs()) * hsl[1];
    sector(hsl[0], c, hsl[2] - 0.5 * c)
}

/// Hue in degrees, saturation and value in 0..1.
pub fn srgb_to_hsv(rgb: Vec3) -> Vec3 {
    let (mx, mn, h) = hue_parts(rgb);
    [h, if mx <= 1e-12 { 0.0 } else { (mx - mn) / mx }, mx]
}

pub fn hsv_to_srgb(hsv: Vec3) -> Vec3 {
    let c = hsv[2] * hsv[1];
    sector(hsv[0], c, hsv[2] - c)
}

fn sector(hue: f64, c: f64, m: f64) -> Vec3 {
    let h = if hue.is_finite() { hue.rem_euclid(360.0) / 60.0 } else { 0.0 };
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

/// CMYK from RGB by arithmetic only: full gray replacement and no ink model. Use
/// [`super::to_press_cmyk`] for real inks.
pub fn srgb_to_cmyk_simple(rgb: Vec3) -> [f64; 4] {
    let mx = rgb[0].max(rgb[1]).max(rgb[2]).clamp(0.0, 1.0);
    if mx <= 0.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let ink = |v: f64| ((mx - v) / mx).clamp(0.0, 1.0);
    [ink(rgb[0]), ink(rgb[1]), ink(rgb[2]), 1.0 - mx]
}

pub fn cmyk_simple_to_srgb(c: [f64; 4]) -> Vec3 {
    let ch = |v: f64| (1.0 - v.clamp(0.0, 1.0)) * (1.0 - c[3].clamp(0.0, 1.0));
    [ch(c[0]), ch(c[1]), ch(c[2])]
}

/// Chromaticity of a black body, from 1000 to 25000 K. Values outside the range clip to it.
/// The two approximations differ by less than 0.0005 from the published values.
pub fn planckian_xy(kelvin: f64) -> [f64; 2] {
    let t = if kelvin.is_finite() { kelvin.clamp(1000.0, 25000.0) } else { 6500.0 };
    if t < 4000.0 {
        // Krystek 1985, in the CIE 1960 diagram.
        let u = (0.860_117_757 + 1.541_182_54e-4 * t + 1.286_412_12e-7 * t * t)
            / (1.0 + 8.424_202_35e-4 * t + 7.081_451_63e-7 * t * t);
        let v = (0.317_398_726 + 4.228_062_45e-5 * t + 4.204_816_91e-8 * t * t)
            / (1.0 - 2.897_418_16e-5 * t + 1.614_560_53e-7 * t * t);
        let d = 2.0 * u - 8.0 * v + 4.0;
        return [3.0 * u / d, 2.0 * v / d];
    }
    // The cubic approximation by Kim and others, 2002.
    let (a, a2) = (1e3 / t, 1e6 / (t * t));
    let x = -3.025_846_9 * a2 * a + 2.107_037_9 * a2 + 0.222_634_7 * a + 0.240_390;
    let y = 3.081_758_0 * x * x * x - 5.873_386_70 * x * x + 3.751_129_97 * x - 0.370_014_83;
    [x, y]
}

/// Chromaticity of CIE daylight, from 4000 to 25000 K. D65 is at 6504 K.
pub fn daylight_xy(kelvin: f64) -> [f64; 2] {
    let t = if kelvin.is_finite() { kelvin.clamp(4000.0, 25000.0) } else { 6504.0 };
    let (u, u2) = (1e3 / t, 1e6 / (t * t));
    let u3 = u2 * u;
    let x = if t <= 7000.0 {
        -4.6070 * u3 + 2.9678 * u2 + 0.099_11 * u + 0.244_063
    } else {
        -2.0064 * u3 + 1.9018 * u2 + 0.247_48 * u + 0.237_040
    };
    [x, -3.0 * x * x + 2.870 * x - 0.275]
}

/// The color of a light source on an sRGB display. The largest channel is 1.
pub fn kelvin_to_srgb(kelvin: f64) -> Vec3 {
    let lin = map3(mul(&SRGB.from_xyz_d65, xy_to_xyz(planckian_xy(kelvin))), |v| v.max(0.0));
    let mx = lin[0].max(lin[1]).max(lin[2]).max(1e-9);
    map3(lin, |v| linear_to_srgb(v / mx))
}

/// Correlated color temperature of a chromaticity (McCamy). The error is below 2 K for
/// daylight between 5000 and 7000 K, and grows outside 2850 to 9000 K.
pub fn xy_to_kelvin(xy: [f64; 2]) -> f64 {
    let d = 0.1858 - xy[1];
    let n = (xy[0] - 0.3320) / if d.abs() < 1e-9 { 1e-9 } else { d };
    ((449.0 * n + 3525.0) * n + 6823.3) * n + 5520.33
}

/// Relative luminance as WCAG 2 defines it.
pub fn relative_luminance(rgb: Vec3) -> f64 {
    let l = map3(map3(rgb, |v| v.clamp(0.0, 1.0)), srgb_to_linear);
    0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
}

/// The WCAG 2 contrast ratio, from 1 to 21.
pub fn contrast_ratio(a: Vec3, b: Vec3) -> f64 {
    let (x, y) = (relative_luminance(a), relative_luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The color nearest to `color` with the same hue that reaches `target` contrast on `background`.
/// `None` means that neither black nor white reaches the target.
pub fn nearest_with_contrast(color: Vec3, background: Vec3, target: f64) -> Option<Vec3> {
    if contrast_ratio(color, background) >= target {
        return Some(color);
    }
    let lch = srgb_to_oklch(color);
    // Compare 8-bit colors, because the caller writes 8-bit colors.
    let at = |l: f64| from_u8(to_u8(oklch_to_srgb_in_gamut([l, lch[1], lch[2]])));
    let search = |end: f64| {
        if contrast_ratio(at(end), background) < target {
            return None;
        }
        let (mut bad, mut good) = (lch[0], end);
        for _ in 0..24 {
            let mid = 0.5 * (bad + good);
            if contrast_ratio(at(mid), background) >= target { good = mid } else { bad = mid }
        }
        Some((at(good), (good - lch[0]).abs()))
    };
    match (search(0.0), search(1.0)) {
        (Some(a), Some(b)) => Some(if a.1 <= b.1 { a.0 } else { b.0 }),
        (a, b) => a.or(b).map(|v| v.0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harmony {
    Complementary,
    SplitComplementary,
    Analogous,
    Triadic,
    Square,
    Tetradic,
    Monochromatic,
    Shades,
}

impl Harmony {
    pub const NAMES: &'static [&'static str] =
        &["complementary", "splitComplementary", "analogous", "triadic", "square", "tetradic", "monochromatic", "shades"];

    pub fn from_index(i: usize) -> Harmony {
        use Harmony::*;
        [Complementary, SplitComplementary, Analogous, Triadic, Square, Tetradic, Monochromatic, Shades][i.min(7)]
    }
}

/// Colors that fit `base`. The first color is `base`. With `perceptual`, the hue turns in Oklch
/// and all colors keep the lightness. Without it, the hue turns in HSL.
pub fn harmony(base: Vec3, rule: Harmony, angle: f64, perceptual: bool) -> Vec<Vec3> {
    let turn = |d: f64| {
        if perceptual {
            let c = srgb_to_oklch(base);
            oklch_to_srgb_in_gamut([c[0], c[1], c[2] + d])
        } else {
            let c = srgb_to_hsl(base);
            hsl_to_srgb([c[0] + d, c[1], c[2]])
        }
    };
    let angles: &[f64] = match rule {
        Harmony::Complementary => &[180.0],
        Harmony::SplitComplementary => &[180.0 - angle, 180.0 + angle],
        Harmony::Analogous => &[-angle, angle, -2.0 * angle, 2.0 * angle],
        Harmony::Triadic => &[120.0, 240.0],
        Harmony::Square => &[90.0, 180.0, 270.0],
        Harmony::Tetradic => &[angle * 2.0, 180.0, 180.0 + angle * 2.0],
        Harmony::Monochromatic | Harmony::Shades => &[],
    };
    let mut out = vec![base];
    out.extend(angles.iter().map(|&d| turn(d)));
    let c = srgb_to_oklch(base);
    match rule {
        // The same hue: two lighter and two darker colors.
        Harmony::Monochromatic => out.extend(
            [(0.5, 0.45), (0.25, 0.8), (-0.25, 0.9), (-0.5, 0.7)].map(|(dl, k)| {
                let l = if dl > 0.0 { c[0] + (1.0 - c[0]) * dl } else { c[0] * (1.0 + dl) };
                oklch_to_srgb_in_gamut([l, c[1] * k, c[2]])
            }),
        ),
        Harmony::Shades => out.extend([0.8, 0.6, 0.4, 0.2].map(|k| oklch_to_srgb_in_gamut([c[0] * k, c[1] * k, c[2]]))),
        _ => {}
    }
    out
}

/// CIE 1976 color difference.
pub fn delta_e_76(a: Vec3, b: Vec3) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// CIE 1994 color difference with the weights for graphic arts. `a` is the reference color.
pub fn delta_e_94(a: Vec3, b: Vec3) -> f64 {
    let (c1, c2) = (a[1].hypot(a[2]), b[1].hypot(b[2]));
    let (dl, dc) = (a[0] - b[0], c1 - c2);
    let dh2 = ((a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2) - dc * dc).max(0.0);
    let (sc, sh) = (1.0 + 0.045 * c1, 1.0 + 0.015 * c1);
    (dl * dl + (dc / sc).powi(2) + dh2 / (sh * sh)).sqrt()
}

/// CIEDE2000 color difference (Sharma, Wu and Dalal 2005).
pub fn delta_e_2000(a: Vec3, b: Vec3) -> f64 {
    const P7: f64 = 6_103_515_625.0; // 25 to the power of 7
    let c_mean = 0.5 * (a[1].hypot(a[2]) + b[1].hypot(b[2]));
    let c7 = c_mean.powi(7);
    let g = 0.5 * (1.0 - (c7 / (c7 + P7)).sqrt());
    let prime = |v: Vec3| {
        let ap = (1.0 + g) * v[1];
        let c = ap.hypot(v[2]);
        (c, if c == 0.0 { 0.0 } else { v[2].atan2(ap).to_degrees().rem_euclid(360.0) })
    };
    let ((c1, h1), (c2, h2)) = (prime(a), prime(b));
    let gray = c1 * c2 == 0.0;
    let diff = h2 - h1;
    let dh = if gray {
        0.0
    } else if diff > 180.0 {
        diff - 360.0
    } else if diff < -180.0 {
        diff + 360.0
    } else {
        diff
    };
    let h_mean = if gray {
        h1 + h2
    } else if diff.abs() <= 180.0 {
        0.5 * (h1 + h2)
    } else if h1 + h2 < 360.0 {
        0.5 * (h1 + h2 + 360.0)
    } else {
        0.5 * (h1 + h2 - 360.0)
    };
    let (l_mean, cp_mean) = (0.5 * (a[0] + b[0]), 0.5 * (c1 + c2));
    let cosd = |d: f64| d.to_radians().cos();
    let t = 1.0 - 0.17 * cosd(h_mean - 30.0) + 0.24 * cosd(2.0 * h_mean) + 0.32 * cosd(3.0 * h_mean + 6.0)
        - 0.20 * cosd(4.0 * h_mean - 63.0);
    let cp7 = cp_mean.powi(7);
    let rc = 2.0 * (cp7 / (cp7 + P7)).sqrt();
    let l50 = (l_mean - 50.0).powi(2);
    let sl = 1.0 + 0.015 * l50 / (20.0 + l50).sqrt();
    let sc = 1.0 + 0.045 * cp_mean;
    let sh = 1.0 + 0.015 * cp_mean * t;
    let theta = 30.0 * (-((h_mean - 275.0) / 25.0).powi(2)).exp();
    let rt = -(2.0 * theta).to_radians().sin() * rc;
    let dl = (b[0] - a[0]) / sl;
    let dc = (c2 - c1) / sc;
    let dhp = 2.0 * (c1 * c2).sqrt() * (0.5 * dh).to_radians().sin() / sh;
    (dl * dl + dc * dc + dhp * dhp + rt * dc * dhp).max(0.0).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn close(a: Vec3, b: Vec3, tolerance: f64) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() <= tolerance), "{a:?} is not {b:?}");
    }

    /// The colors of a cube with 5 steps for each channel.
    fn cube() -> impl Iterator<Item = Vec3> {
        (0..125).map(|i| [(i / 25) as f64 / 4.0, (i / 5 % 5) as f64 / 4.0, (i % 5) as f64 / 4.0])
    }

    /// The test data of "The CIEDE2000 Color-Difference Formula" by Sharma, Wu and Dalal, 2005.
    const CIEDE2000: [(Vec3, Vec3, f64); 34] = [
        ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
        ([50.0, 3.1571, -77.2803], [50.0, 0.0, -82.7485], 2.8615),
        ([50.0, 2.8361, -74.02], [50.0, 0.0, -82.7485], 3.4412),
        ([50.0, -1.3802, -84.2814], [50.0, 0.0, -82.7485], 1.0),
        ([50.0, -1.1848, -84.8006], [50.0, 0.0, -82.7485], 1.0),
        ([50.0, -0.9009, -85.5211], [50.0, 0.0, -82.7485], 1.0),
        ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
        ([50.0, -1.0, 2.0], [50.0, 0.0, 0.0], 2.3669),
        ([50.0, 2.49, -0.001], [50.0, -2.49, 0.0009], 7.1792),
        ([50.0, 2.49, -0.001], [50.0, -2.49, 0.001], 7.1792),
        ([50.0, 2.49, -0.001], [50.0, -2.49, 0.0011], 7.2195),
        ([50.0, 2.49, -0.001], [50.0, -2.49, 0.0012], 7.2195),
        ([50.0, -0.001, 2.49], [50.0, 0.0009, -2.49], 4.8045),
        ([50.0, -0.001, 2.49], [50.0, 0.001, -2.49], 4.8045),
        ([50.0, -0.001, 2.49], [50.0, 0.0011, -2.49], 4.7461),
        ([50.0, 2.5, 0.0], [50.0, 0.0, -2.5], 4.3065),
        ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
        ([50.0, 2.5, 0.0], [61.0, -5.0, 29.0], 22.8977),
        ([50.0, 2.5, 0.0], [56.0, -27.0, -3.0], 31.903),
        ([50.0, 2.5, 0.0], [58.0, 24.0, 15.0], 19.4535),
        ([50.0, 2.5, 0.0], [50.0, 3.1736, 0.5854], 1.0),
        ([50.0, 2.5, 0.0], [50.0, 3.2972, 0.0], 1.0),
        ([50.0, 2.5, 0.0], [50.0, 1.8634, 0.5757], 1.0),
        ([50.0, 2.5, 0.0], [50.0, 3.2592, 0.335], 1.0),
        ([60.2574, -34.0099, 36.2677], [60.4626, -34.1751, 39.4387], 1.2644),
        ([63.0109, -31.0961, -5.8663], [62.8187, -29.7946, -4.0864], 1.263),
        ([61.2901, 3.7196, -5.3901], [61.4292, 2.248, -4.962], 1.8731),
        ([35.0831, -44.1164, 3.7933], [35.0232, -40.0716, 1.5901], 1.8645),
        ([22.7233, 20.0904, -46.694], [23.0331, 14.973, -42.5619], 2.0373),
        ([36.4612, 47.858, 18.3852], [36.2715, 50.5065, 21.2231], 1.4146),
        ([90.8027, -2.0831, 1.441], [91.1528, -1.6435, 0.0447], 1.4441),
        ([90.9257, -0.5406, -0.9208], [88.6381, -0.8985, -0.7239], 1.5381),
        ([6.7747, -0.2908, -2.4247], [5.8714, -0.0985, -2.2286], 0.6377),
        ([2.0776, 0.0795, -1.135], [0.9033, -0.0636, -0.5514], 0.9082),
    ];

    #[test]
    fn delta_e_2000_gives_the_published_test_data() {
        for (a, b, want) in CIEDE2000 {
            for (x, y) in [(a, b), (b, a)] {
                let d = delta_e_2000(x, y);
                assert!((d - want).abs() < 1e-4, "{x:?} {y:?}: {d} is not {want}");
            }
            assert_eq!(delta_e_2000(a, a), 0.0);
        }
    }

    #[test]
    fn the_older_color_differences_have_known_values() {
        assert_eq!(delta_e_76([50.0, 0.0, 0.0], [50.0, 3.0, 4.0]), 5.0);
        // C = 5 in the reference: SC = 1.225, SH = 1.075. The colors differ in chroma only.
        let d = delta_e_94([50.0, 3.0, 4.0], [50.0, 6.0, 8.0]);
        assert!((d - 5.0 / 1.225).abs() < 1e-12);
        // The colors differ in hue only.
        let d = delta_e_94([50.0, 5.0, 0.0], [50.0, -5.0, 0.0]);
        assert!((d - 10.0 / 1.075).abs() < 1e-12);
        assert_eq!(delta_e_94([10.0, 0.0, 0.0], [12.0, 0.0, 0.0]), 2.0);
    }

    #[test]
    fn srgb_colors_have_the_published_coordinates() {
        close(srgb_to_xyz_d65([1.0; 3]), [0.95046, 1.0, 1.08906], 1e-4);
        close(srgb_to_xyz_d50([1.0; 3]), D50, 1e-9);
        close(srgb_to_xyz_d65([1.0, 0.0, 0.0]), [0.4124, 0.2126, 0.0193], 1e-4);
        close(srgb_to_lab([1.0, 0.0, 0.0]), [54.29, 80.81, 69.89], 0.02);
        close(srgb_to_lab([0.0, 1.0, 0.0]), [87.82, -79.29, 80.99], 0.02);
        close(srgb_to_lab([0.0, 0.0, 1.0]), [29.57, 68.30, -112.03], 0.02);
        close(srgb_to_lab([1.0; 3]), [100.0, 0.0, 0.0], 1e-9);
        close(srgb_to_oklab([1.0, 0.0, 0.0]), [0.62796, 0.22486, 0.12585], 1e-5);
        close(srgb_to_oklab([1.0; 3]), [1.0, 0.0, 0.0], 1e-5);
        close(srgb_to_oklch([0.0, 0.0, 1.0]), [0.45201, 0.31321, 264.052], 1e-3);
        close(srgb_to_hsl([0.75, 0.25, 0.25]), [0.0, 0.5, 0.5], 1e-12);
        close(srgb_to_hsv([0.25, 0.5, 0.75]), [210.0, 2.0 / 3.0, 0.75], 1e-12);
        assert_eq!(srgb_to_cmyk_simple([0.0; 3]), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(srgb_to_cmyk_simple([0.5, 0.25, 0.0]), [0.0, 0.5, 1.0, 0.5]);
    }

    #[test]
    fn each_conversion_has_an_inverse() {
        for c in cube() {
            close(xyz_d65_to_srgb(srgb_to_xyz_d65(c)), c, 1e-9);
            close(xyz_d50_to_srgb(srgb_to_xyz_d50(c)), c, 1e-9);
            close(lab_to_srgb(srgb_to_lab(c)), c, 1e-9);
            close(oklab_to_srgb(srgb_to_oklab(c)), c, 1e-9);
            close(from_polar(to_polar(srgb_to_lab(c))), srgb_to_lab(c), 1e-9);
            close(hsl_to_srgb(srgb_to_hsl(c)), c, 1e-9);
            close(hsv_to_srgb(srgb_to_hsv(c)), c, 1e-9);
            close(cmyk_simple_to_srgb(srgb_to_cmyk_simple(c)), c, 1e-9);
            close(oklch_to_srgb_in_gamut(srgb_to_oklch(c)), c, 1e-3);
        }
        // Colors outside the gamut survive because the transfer curve has an odd extension.
        close(lab_to_srgb(srgb_to_lab([1.3, -0.2, 0.4])), [1.3, -0.2, 0.4], 1e-9);
        for v in 0..=255u8 {
            assert_eq!(to_u8(from_u8([v, 0, 255])), [v, 0, 255]);
        }
        assert_eq!(to_u8([f64::NAN, -3.0, f64::INFINITY]), [0, 0, 255]);
    }

    #[test]
    fn a_matrix_has_an_inverse_or_none() {
        let m = [[2.0, 1.0, 0.5], [0.3, 4.0, 1.0], [1.0, 0.2, 3.0]];
        let p = mat_mul(&m, &invert(&m).unwrap());
        for r in 0..3 {
            close(p[r], IDENTITY[r], 1e-12);
        }
        assert!(invert(&[[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [1.0, 0.0, 1.0]]).is_none());
        assert!(invert(&[[f64::NAN; 3]; 3]).is_none());
        close(mul(&bradford(D65, D50), D65), D50, 1e-12);
    }

    #[test]
    fn light_sources_have_the_published_chromaticity() {
        let near = |a: [f64; 2], b: [f64; 2], t: f64| {
            assert!((a[0] - b[0]).abs() < t && (a[1] - b[1]).abs() < t, "{a:?} {b:?}")
        };
        near(planckian_xy(2856.0), [0.4476, 0.4074], 5e-4); // illuminant A
        near(planckian_xy(1000.0), [0.6528, 0.3444], 5e-4);
        near(planckian_xy(3999.99), planckian_xy(4000.0), 1e-4);
        near(planckian_xy(4000.0), [0.3805, 0.3768], 2e-4);
        near(daylight_xy(6504.0), [0.3127, 0.3291], 2e-4); // D65
        near(daylight_xy(5003.0), [0.3457, 0.3587], 2e-4); // D50
        assert!((xy_to_kelvin([0.3127, 0.3290]) - 6504.0).abs() < 5.0);
        assert!((xy_to_kelvin(planckian_xy(4000.0)) - 4000.0).abs() < 20.0);
        let (warm, cold) = (kelvin_to_srgb(2000.0), kelvin_to_srgb(12000.0));
        assert!(warm[0] > 0.9999 && warm[1] < 0.6 && warm[2] < 0.2, "{warm:?}");
        assert!(cold[2] > 0.9999 && cold[0] < 0.8, "{cold:?}");
        for k in [f64::NAN, -1.0, 0.0, 1e30] {
            assert!(kelvin_to_srgb(k).iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn the_contrast_ratio_agrees_with_wcag() {
        assert!((contrast_ratio([1.0; 3], [0.0; 3]) - 21.0).abs() < 1e-9);
        assert_eq!(contrast_ratio([0.3; 3], [0.3; 3]), 1.0);
        // #767676 is the lightest gray that reaches 4.5 on white, and #777777 does not reach it.
        let gray = |v: u8| contrast_ratio(from_u8([v; 3]), [1.0; 3]);
        assert!(gray(0x76) >= 4.5 && gray(0x77) < 4.5);
        let orange = from_u8([255, 128, 0]);
        let c = nearest_with_contrast(orange, [1.0; 3], 4.5).unwrap();
        let r = contrast_ratio(c, [1.0; 3]);
        assert!((4.5..4.65).contains(&r), "{r}");
        assert!((srgb_to_oklch(c)[2] - srgb_to_oklch(orange)[2]).abs() < 3.0);
        // No color reaches 7 on a middle gray, and a good color does not change.
        assert_eq!(nearest_with_contrast([0.6; 3], from_u8([119; 3]), 7.0), None);
        assert_eq!(nearest_with_contrast([0.0; 3], [1.0; 3], 7.0), Some([0.0; 3]));
    }

    #[test]
    fn harmony_turns_the_hue() {
        let red = [1.0, 0.0, 0.0];
        assert_eq!(harmony(red, Harmony::Complementary, 30.0, false), vec![red, [0.0, 1.0, 1.0]]);
        assert_eq!(harmony(red, Harmony::Triadic, 30.0, false), vec![red, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        for i in 0..Harmony::NAMES.len() {
            for perceptual in [false, true] {
                let list = harmony([0.8, 0.4, 0.1], Harmony::from_index(i), 30.0, perceptual);
                assert!((2..=5).contains(&list.len()) && list[0] == [0.8, 0.4, 0.1]);
                assert!(list.iter().flatten().all(|v| (-1e-9..=1.0 + 1e-9).contains(v)), "{i} {list:?}");
            }
        }
        // All colors of a perceptual triad have the same lightness.
        let base = srgb_to_oklab([0.5, 0.4, 0.35])[0];
        for c in harmony([0.5, 0.4, 0.35], Harmony::Triadic, 30.0, true) {
            assert!((srgb_to_oklab(c)[0] - base).abs() < 1e-3);
        }
    }
}
