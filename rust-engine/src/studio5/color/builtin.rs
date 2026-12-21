//! The profiles that the program makes. No file on the disk is necessary.

use std::sync::{Arc, LazyLock, OnceLock};

use super::curve::{Curve, Param};
use super::icc::{Class, Profile, Space};
use super::spaces::{D50, D65, Vec3};
use super::writer::{Version, gray_profile, lab_profile, rgb_profile};

/// ICC bytes together with their parsed form.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub bytes: Arc<Vec<u8>>,
    pub profile: Arc<Profile>,
}

impl Loaded {
    pub fn new(bytes: Vec<u8>) -> Result<Loaded, String> {
        let profile = Arc::new(Profile::parse(&bytes)?);
        Ok(Loaded { bytes: Arc::new(bytes), profile })
    }
}

/// Labels for menus and command parameters. The order is the order of [`get`].
pub const NAMES: &[&str] = &[
    "sRGB",
    "Display P3",
    "Adobe RGB compatible",
    "ProPhoto compatible",
    "Rec. 709",
    "Rec. 2020",
    "Linear sRGB",
    "Gray Gamma 2.2",
    "Gray Dot Gain 20%",
    "Lab D50",
    "RattleCraft Coated 300%",
];

pub const SRGB: usize = 0;
pub const DISPLAY_P3: usize = 1;
pub const ADOBE_RGB: usize = 2;
pub const PRO_PHOTO: usize = 3;
pub const REC_709: usize = 4;
pub const REC_2020: usize = 5;
pub const LINEAR: usize = 6;
pub const GRAY_GAMMA: usize = 7;
pub const COATED: usize = 10;

const P_SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
const P_P3: [[f64; 2]; 3] = [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060]];
const P_ADOBE: [[f64; 2]; 3] = [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06]];
const P_PRO_PHOTO: [[f64; 2]; 3] = [[0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001]];
const P_REC2020: [[f64; 2]; 3] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]];

/// The inverse of a camera curve `y = alpha x^0.45 - (alpha - 1)` with the slope 4.5 below `beta`.
fn video_curve(alpha: f64, beta: f64) -> Curve {
    Curve::Param(Param {
        g: 1.0 / 0.45,
        a: 1.0 / alpha,
        b: (alpha - 1.0) / alpha,
        c: 1.0 / 4.5,
        d: 4.5 * beta,
        e: 0.0,
        f: 0.0,
    })
}

/// The luminance of paper with a black ink. A 50 % tint prints as `50 % + gain`.
pub fn dot_gain_curve(gain: f64) -> Curve {
    Curve::sampled(1024, |gray| {
        let ink = 1.0 - gray;
        1.0 - (ink + 4.0 * gain * ink * (1.0 - ink))
    })
}

/// The bytes of a built-in profile in one of the two ICC versions.
pub fn build(index: usize, version: Version) -> Option<Vec<u8>> {
    let rgb = |name: &str, primaries, white: Vec3, trc: Curve| rgb_profile(version, name, primaries, white, &trc);
    // Gamma values of the published encodings: 2 + 51/256 and 1 + 205/256.
    let adobe_gamma = Curve::gamma(563.0 / 256.0);
    match index {
        0 => rgb("sRGB (RattleCraft)", P_SRGB, D65, Curve::srgb()),
        1 => rgb("Display P3 (RattleCraft)", P_P3, D65, Curve::srgb()),
        2 => rgb("Compatible with Adobe RGB (1998)", P_ADOBE, D65, adobe_gamma),
        3 => rgb("Compatible with ProPhoto RGB", P_PRO_PHOTO, D50, Curve::gamma(461.0 / 256.0)),
        4 => rgb("Rec. 709 (RattleCraft)", P_SRGB, D65, video_curve(1.099, 0.018)),
        5 => rgb("Rec. 2020 (RattleCraft)", P_REC2020, D65, video_curve(1.099_296_826_809_44, 0.018_053_968_510_807)),
        6 => rgb("Linear sRGB (RattleCraft)", P_SRGB, D65, Curve::Linear),
        7 => Some(gray_profile(version, Class::Display, "Gray Gamma 2.2 (RattleCraft)", &adobe_gamma)),
        8 => Some(gray_profile(version, Class::Output, "Gray Dot Gain 20 % (RattleCraft)", &dot_gain_curve(0.2))),
        9 => Some(lab_profile(version, "Lab D50 (RattleCraft)")),
        // The tables exist only in the form that all programs read.
        10 => super::ink::profile(&super::ink::Press::coated()).ok(),
        _ => None,
    }
}

/// A built-in profile. The first call makes it.
pub fn get(index: usize) -> &'static Loaded {
    static CACHE: LazyLock<Vec<OnceLock<Loaded>>> = LazyLock::new(|| NAMES.iter().map(|_| OnceLock::new()).collect());
    let index = index.min(NAMES.len() - 1);
    crate::studio5::once::once(&CACHE[index], || {
        // The tests build each profile, so the data is always valid.
        build(index, Version::V4).and_then(|b| Loaded::new(b).ok()).unwrap_or_else(|| unreachable!("built-in profile {index}"))
    })
}

/// The index of the built-in profile with exactly these bytes.
pub fn index_of(profile: &Profile) -> Option<usize> {
    (0..NAMES.len()).find(|&i| get(i).profile.id == profile.id)
}

/// The built-in profile for a color space.
pub fn default_for(space: Space) -> usize {
    match space {
        Space::Gray => GRAY_GAMMA,
        Space::Cmyk => COATED,
        _ => SRGB,
    }
}
