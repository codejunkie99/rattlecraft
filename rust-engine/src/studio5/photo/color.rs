//! Color spaces, white points and transfer curves for the photo commands.
//!
//! The photo commands work with linear light in the Rec. 2020 primaries and the D65 white point.
//! This gamut contains almost all surface colors, so a strong edit does not clip early.

use std::sync::LazyLock;

use super::fastmath::{UnitLut, cbrt};
use super::linalg::Mat3;

pub type Xy = (f64, f64);

pub const D65: Xy = (0.312_7, 0.329_0);
/// The white point of the ICC and DNG connection space.
pub const D50: Xy = (0.345_70, 0.358_50);

pub const SRGB_PRIMARIES: [Xy; 3] = [(0.64, 0.33), (0.30, 0.60), (0.15, 0.06)];
pub const REC2020_PRIMARIES: [Xy; 3] = [(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)];

pub fn xy_to_xyz(p: Xy) -> [f64; 3] {
    [p.0 / p.1, 1.0, (1.0 - p.0 - p.1) / p.1]
}

pub fn xyz_to_xy(v: [f64; 3]) -> Xy {
    let s = v[0] + v[1] + v[2];
    if s > 0.0 { (v[0] / s, v[1] / s) } else { D50 }
}

/// The matrix from linear RGB with these primaries to XYZ. White gives Y = 1.
pub fn rgb_to_xyz(primaries: [Xy; 3], white: Xy) -> Mat3 {
    let c = primaries.map(xy_to_xyz);
    let m = Mat3([c[0][0], c[1][0], c[2][0], c[0][1], c[1][1], c[2][1], c[0][2], c[1][2], c[2][2]]);
    let s = m.inverse().map_or([1.0; 3], |i| i.vec(xy_to_xyz(white)));
    m.mul(&Mat3::diag(s[0], s[1], s[2]))
}

const BRADFORD: Mat3 = Mat3([0.8951, 0.2664, -0.1614, -0.7502, 1.7135, 0.0367, 0.0389, -0.0685, 1.0296]);

/// The Bradford adaptation from one white point to another, in XYZ.
pub fn adapt(from: Xy, to: Xy) -> Mat3 {
    let (a, b) = (BRADFORD.vec(xy_to_xyz(from)), BRADFORD.vec(xy_to_xyz(to)));
    let k = |i: usize| (b[i] / a[i]).clamp(0.05, 20.0);
    let inv = BRADFORD.inverse().unwrap_or(Mat3::IDENTITY);
    inv.mul(&Mat3::diag(k(0), k(1), k(2))).mul(&BRADFORD)
}

/// Matrices between the working space and the other spaces of the pipeline.
pub struct Spaces {
    pub srgb_to_work: [f32; 9],
    pub work_to_srgb: [f32; 9],
    pub work_to_xyz: Mat3,
    pub xyz_to_work: Mat3,
    /// XYZ with the D50 white point (the DNG connection space) to the working space.
    pub xyz50_to_work: Mat3,
    pub work_to_lms: [f32; 9],
    pub lms_to_work: [f32; 9],
    /// The luminance weights of the working space.
    pub luma: [f32; 3],
}

pub static SPACES: LazyLock<Spaces> = LazyLock::new(|| {
    let s = rgb_to_xyz(SRGB_PRIMARIES, D65);
    let w = rgb_to_xyz(REC2020_PRIMARIES, D65);
    let xyz_to_work = w.inverse().unwrap_or(Mat3::IDENTITY);
    let work_to_srgb = s.inverse().unwrap_or(Mat3::IDENTITY).mul(&w);
    // Oklab defines its cone response for linear sRGB.
    let srgb_to_lms = Mat3([
        0.412_221_470_8,
        0.536_332_536_3,
        0.051_445_992_9,
        0.211_903_498_2,
        0.680_699_545_1,
        0.107_396_956_6,
        0.088_302_461_9,
        0.281_718_837_6,
        0.629_978_700_5,
    ]);
    let work_to_lms = srgb_to_lms.mul(&work_to_srgb);
    Spaces {
        srgb_to_work: xyz_to_work.mul(&s).as_f32(),
        work_to_srgb: work_to_srgb.as_f32(),
        work_to_xyz: w,
        xyz_to_work,
        xyz50_to_work: xyz_to_work.mul(&adapt(D50, D65)),
        work_to_lms: work_to_lms.as_f32(),
        lms_to_work: work_to_lms.inverse().unwrap_or(Mat3::IDENTITY).as_f32(),
        luma: [w.0[3] as f32, w.0[4] as f32, w.0[5] as f32],
    }
});

#[inline(always)]
pub fn mul3(m: &[f32; 9], v: [f32; 3]) -> [f32; 3] {
    [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[3] * v[0] + m[4] * v[1] + m[5] * v[2], m[6] * v[0] + m[7] * v[1] + m[8] * v[2]]
}

/// Cone response to Oklab: lightness, green-red, blue-yellow.
#[inline(always)]
pub fn lms_to_oklab(v: [f32; 3]) -> [f32; 3] {
    let (l, m, s) = (cbrt(v[0]), cbrt(v[1]), cbrt(v[2]));
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_046_8 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

#[inline(always)]
pub fn oklab_to_lms(v: [f32; 3]) -> [f32; 3] {
    let l = v[0] + 0.396_337_78 * v[1] + 0.215_803_76 * v[2];
    let m = v[0] - 0.105_561_346 * v[1] - 0.063_854_17 * v[2];
    let s = v[0] - 0.089_484_18 * v[1] - 1.291_485_5 * v[2];
    [l * l * l, m * m * m, s * s * s]
}

/// Oklab of an 8-bit sRGB color.
pub fn srgb8_to_oklab(c: [u8; 3]) -> [f32; 3] {
    let t = &*DECODE8;
    let lin = [t[c[0] as usize], t[c[1] as usize], t[c[2] as usize]];
    lms_to_oklab(mul3(&SPACES.work_to_lms, mul3(&SPACES.srgb_to_work, lin)))
}

pub fn srgb_decode(v: f64) -> f64 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn srgb_encode(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Linear light for each 8-bit sRGB value.
pub static DECODE8: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| srgb_decode(i as f64 / 255.0) as f32));

static ENCODE: LazyLock<UnitLut> = LazyLock::new(|| UnitLut::new(4096, |u| srgb_encode((u as f64).powi(2)) as f32));
static DECODE: LazyLock<UnitLut> = LazyLock::new(|| UnitLut::new(4096, |v| srgb_decode(v as f64) as f32));

/// The transfer curves of sRGB from tables. The struct holds references, so pixel loops do not
/// check the initialization of the tables for each pixel.
#[derive(Clone, Copy)]
pub struct Transfer {
    enc: &'static UnitLut,
    dec: &'static UnitLut,
}

impl Transfer {
    pub fn get() -> Self {
        Self { enc: &ENCODE, dec: &DECODE }
    }

    /// Linear light to an encoded value. The input is limited to 0..1.
    #[inline(always)]
    pub fn encode(&self, x: f32) -> f32 {
        self.enc.get(x.max(0.0).sqrt())
    }

    /// Encoded value to linear light. The input is limited to 0..1.
    #[inline(always)]
    pub fn decode(&self, x: f32) -> f32 {
        self.dec.get(x)
    }
}

/// CIE 1960 coordinates, in which color temperature lines are straight.
pub fn xy_to_uv(p: Xy) -> (f64, f64) {
    let d = 1.5 - p.0 + 6.0 * p.1;
    (2.0 * p.0 / d, 3.0 * p.1 / d)
}

pub fn uv_to_xy(u: f64, v: f64) -> Xy {
    let d = u - 4.0 * v + 2.0;
    (1.5 * u / d, v / d)
}

/// Robertson's table: reciprocal megakelvin, u, v and slope of each isotemperature line.
const ISOTHERMS: [[f64; 4]; 31] = [
    [0.0, 0.18006, 0.26352, -0.24341],
    [10.0, 0.18066, 0.26589, -0.25479],
    [20.0, 0.18133, 0.26846, -0.26876],
    [30.0, 0.18208, 0.27119, -0.28539],
    [40.0, 0.18293, 0.27407, -0.30470],
    [50.0, 0.18388, 0.27709, -0.32675],
    [60.0, 0.18494, 0.28021, -0.35156],
    [70.0, 0.18611, 0.28342, -0.37915],
    [80.0, 0.18740, 0.28668, -0.40955],
    [90.0, 0.18880, 0.28997, -0.44278],
    [100.0, 0.19032, 0.29326, -0.47888],
    [125.0, 0.19462, 0.30141, -0.58204],
    [150.0, 0.19962, 0.30921, -0.70471],
    [175.0, 0.20525, 0.31647, -0.84901],
    [200.0, 0.21142, 0.32312, -1.0182],
    [225.0, 0.21807, 0.32909, -1.2168],
    [250.0, 0.22511, 0.33439, -1.4512],
    [275.0, 0.23247, 0.33904, -1.7298],
    [300.0, 0.24010, 0.34308, -2.0637],
    [325.0, 0.24792, 0.34655, -2.4681],
    [350.0, 0.25591, 0.34951, -2.9641],
    [375.0, 0.26400, 0.35200, -3.5814],
    [400.0, 0.27218, 0.35407, -4.3633],
    [425.0, 0.28039, 0.35577, -5.3762],
    [450.0, 0.28863, 0.35714, -6.7262],
    [475.0, 0.29685, 0.35823, -8.5955],
    [500.0, 0.30505, 0.35907, -11.324],
    [525.0, 0.31320, 0.35968, -15.628],
    [550.0, 0.32129, 0.36011, -23.325],
    [575.0, 0.32931, 0.36038, -40.770],
    [600.0, 0.33724, 0.36051, -116.45],
];

/// One tint step is this distance from the black-body curve in CIE 1960 coordinates. The DNG
/// format uses the same scale: a positive tint corrects a green light with magenta.
const TINT_SCALE: f64 = -3000.0;

/// Direction of an isotemperature line in the (u, v) plane, as a unit vector.
fn isotherm_direction(slope: f64) -> (f64, f64) {
    let l = (1.0 + slope * slope).sqrt();
    (1.0 / l, slope / l)
}

/// The color temperature in kelvin and the tint of a white point.
pub fn xy_to_temperature(p: Xy) -> (f64, f64) {
    let (u, v) = xy_to_uv(p);
    // Distance from an isotemperature line. It is positive on the warm side of the line.
    let distance = |i: usize| {
        let (du, dv) = isotherm_direction(ISOTHERMS[i][3]);
        (v - ISOTHERMS[i][2]) * du - (u - ISOTHERMS[i][1]) * dv
    };
    let last = ISOTHERMS.len() - 1;
    let i = (1..last).find(|&i| distance(i) <= 0.0).unwrap_or(last);
    let (a, b) = (ISOTHERMS[i - 1], ISOTHERMS[i]);
    // `f` is the weight of the first line of the pair.
    let (before, after) = (distance(i - 1).max(0.0), (-distance(i)).max(0.0));
    let f = if before + after > 0.0 { after / (before + after) } else { 0.0 };
    let mix = |k: usize| a[k] * f + b[k] * (1.0 - f);
    let (da, db) = (isotherm_direction(a[3]), isotherm_direction(b[3]));
    let (du, dv) = (da.0 * f + db.0 * (1.0 - f), da.1 * f + db.1 * (1.0 - f));
    let along = ((u - mix(1)) * du + (v - mix(2)) * dv) / (du * du + dv * dv).sqrt();
    (1e6 / mix(0).max(1.0), along * TINT_SCALE)
}

/// The white point for a color temperature in kelvin and a tint.
pub fn temperature_to_xy(kelvin: f64, tint: f64) -> Xy {
    let r = 1e6 / kelvin.clamp(1667.0, 1e6);
    let offset = tint / TINT_SCALE;
    let i = ISOTHERMS[1..].iter().position(|l| r < l[0]).unwrap_or(ISOTHERMS.len() - 2);
    let (a, b) = (ISOTHERMS[i], ISOTHERMS[i + 1]);
    let f = ((b[0] - r) / (b[0] - a[0])).clamp(0.0, 1.0);
    let (u, v) = (a[1] * f + b[1] * (1.0 - f), a[2] * f + b[2] * (1.0 - f));
    let ((au, av), (bu, bv)) = (isotherm_direction(a[3]), isotherm_direction(b[3]));
    let (du, dv) = (au * f + bu * (1.0 - f), av * f + bv * (1.0 - f));
    let l = (du * du + dv * dv).sqrt();
    uv_to_xy(u + du / l * offset, v + dv / l * offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_matrices_agree_with_published_values() {
        let s = rgb_to_xyz(SRGB_PRIMARIES, D65);
        for (a, b) in s.0.iter().zip([0.4124, 0.3576, 0.1805, 0.2126, 0.7152, 0.0722, 0.0193, 0.1192, 0.9505]) {
            assert!((a - b).abs() < 2e-4, "{a} {b}");
        }
        let l = SPACES.luma;
        assert!((l[0] - 0.2627).abs() < 1e-3 && (l[1] - 0.6780).abs() < 1e-3 && (l[2] - 0.0593).abs() < 1e-3);
        // White stays white in each space.
        for m in [SPACES.srgb_to_work, SPACES.work_to_srgb] {
            for v in mul3(&m, [1.0; 3]) {
                assert!((v - 1.0).abs() < 1e-4);
            }
        }
        let w = SPACES.xyz50_to_work.vec(xy_to_xyz(D50));
        assert!(w.iter().all(|v| (v - 1.0).abs() < 1e-3), "{w:?}");
    }

    #[test]
    fn oklab_has_the_published_values_and_round_trips() {
        let white = srgb8_to_oklab([255, 255, 255]);
        assert!((white[0] - 1.0).abs() < 1e-3 && white[1].abs() < 1e-3 && white[2].abs() < 1e-3, "{white:?}");
        let red = srgb8_to_oklab([255, 0, 0]);
        assert!((red[0] - 0.628).abs() < 2e-3 && (red[1] - 0.2249).abs() < 2e-3 && (red[2] - 0.1258).abs() < 2e-3, "{red:?}");
        for c in [[0.2f32, 0.5, 0.9], [0.0, 0.0, 0.0], [1.0, 0.0, 0.1], [0.01, 0.02, 0.005]] {
            let b = mul3(&SPACES.lms_to_work, oklab_to_lms(lms_to_oklab(mul3(&SPACES.work_to_lms, c))));
            for (x, y) in c.iter().zip(b) {
                assert!((x - y).abs() < 2e-5, "{c:?} {b:?}");
            }
        }
    }

    #[test]
    fn the_transfer_tables_are_almost_exact() {
        let t = Transfer::get();
        for i in 0..=10_000 {
            let x = i as f64 / 10_000.0;
            assert!((t.encode(x as f32) as f64 - srgb_encode(x)).abs() < 2e-5, "{x}");
            assert!((t.decode(x as f32) as f64 - srgb_decode(x)).abs() < 1e-6, "{x}");
        }
        for v in 0..256 {
            assert_eq!((t.encode(DECODE8[v]) * 255.0).round() as usize, v);
        }
    }

    #[test]
    fn color_temperatures_agree_with_known_white_points() {
        for (xy, kelvin) in [(D65, 6504.0), (D50, 5003.0), ((0.4476, 0.4074), 2856.0)] {
            let (t, tint) = xy_to_temperature(xy);
            assert!((t / kelvin - 1.0).abs() < 0.01, "{kelvin}: {t}");
            assert!(tint.abs() < 15.0, "{kelvin}: {tint}");
        }
        for kelvin in [2000.0, 3200.0, 5500.0, 9000.0, 20000.0] {
            for tint in [-60.0, 0.0, 40.0] {
                let (t, g) = xy_to_temperature(temperature_to_xy(kelvin, tint));
                assert!((t / kelvin - 1.0).abs() < 0.01 && (g - tint).abs() < 1.0, "{kelvin} {tint} -> {t} {g}");
            }
        }
        // A light with more green has a positive tint in the DNG scale, because the
        // correction adds magenta.
        let green = xy_to_temperature((D65.0, D65.1 + 0.02));
        assert!(green.1 > 5.0, "{green:?}");
    }

    #[test]
    fn adaptation_moves_the_white_point() {
        let m = adapt(D65, D50);
        let w = m.vec(xy_to_xyz(D65));
        for (a, b) in w.iter().zip(xy_to_xyz(D50)) {
            assert!((a - b).abs() < 1e-9);
        }
    }
}
