//! The lens model: distortion, vignetting and lateral chromatic aberration.
//!
//! Positions are relative to the image center. The distance from the center to a corner is 1, so
//! a profile is valid for each image size of the same camera and lens.

use serde::{Deserialize, Serialize};

/// The shape of the image that the lens makes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Projection {
    /// Straight lines stay straight.
    #[default]
    Rectilinear,
    /// Fisheye with a radius that is proportional to the angle.
    Equidistant,
    /// Fisheye with equal areas for equal solid angles.
    Equisolid,
    /// Fisheye that keeps the shape of small objects.
    Stereographic,
}

/// The corrections for one lens. All values are for the way from the corrected image to the file:
/// a corrected radius `r` reads the source radius `r * (1 + k1 r^2 + k2 r^4 + k3 r^6)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LensProfile {
    pub name: String,
    pub projection: Projection,
    /// Focal length relative to the half diagonal. The fisheye projections use it.
    pub focal: f64,
    /// k1, k2 and k3.
    pub distortion: [f64; 3],
    /// Decentering of the lens, p1 and p2 of the Brown-Conrady model.
    pub tangential: [f64; 2],
    /// The light falls to `1 + v1 r^2 + v2 r^4 + v3 r^6`. The correction divides by this value.
    pub vignette: [f64; 3],
    /// Additional size of the red image: `c0 + c1 r^2`.
    pub ca_red: [f64; 2],
    /// Additional size of the blue image: `c0 + c1 r^2`.
    pub ca_blue: [f64; 2],
}

impl Default for LensProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            projection: Projection::Rectilinear,
            focal: 1.3,
            distortion: [0.0; 3],
            tangential: [0.0; 2],
            vignette: [0.0; 3],
            ca_red: [0.0; 2],
            ca_blue: [0.0; 2],
        }
    }
}

impl LensProfile {
    pub fn validate(&self) -> Result<(), String> {
        let small = |v: &[f64], limit: f64| v.iter().all(|x| x.abs() <= limit);
        if self.name.chars().count() > 200 {
            return Err("The name of a lens profile can have 200 characters".into());
        }
        if !(0.1..=50.0).contains(&self.focal) {
            return Err("Lens profile: `focal` must be between 0.1 and 50".into());
        }
        if !small(&self.distortion, 2.0) || !small(&self.tangential, 0.5) || !small(&self.vignette, 4.0) {
            return Err("Lens profile: a distortion or vignette value is too large".into());
        }
        if !small(&self.ca_red, 0.05) || !small(&self.ca_blue, 0.05) {
            return Err("Lens profile: a chromatic aberration value is too large".into());
        }
        Ok(())
    }

    pub fn moves_pixels(&self) -> bool {
        self.projection != Projection::Rectilinear || self.distortion != [0.0; 3] || self.tangential != [0.0; 2] || self.splits_channels()
    }

    /// True when the red and blue channels need their own positions.
    pub fn splits_channels(&self) -> bool {
        self.ca_red != [0.0; 2] || self.ca_blue != [0.0; 2]
    }

    /// The position in the file for a position in the corrected image.
    #[inline(always)]
    pub fn source(&self, x: f64, y: f64) -> (f64, f64) {
        let (x, y) = self.project(x, y);
        let r2 = x * x + y * y;
        let [k1, k2, k3] = self.distortion;
        let k = 1.0 + r2 * (k1 + r2 * (k2 + r2 * k3));
        let [p1, p2] = self.tangential;
        (
            x * k + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x),
            y * k + p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y,
        )
    }

    /// From a perspective image to the projection of the lens.
    #[inline(always)]
    fn project(&self, x: f64, y: f64) -> (f64, f64) {
        if self.projection == Projection::Rectilinear {
            return (x, y);
        }
        let r = (x * x + y * y).sqrt();
        if r < 1e-9 {
            return (x, y);
        }
        let a = (r / self.focal).atan();
        let s = match self.projection {
            Projection::Equidistant => a,
            Projection::Equisolid => 2.0 * (a / 2.0).sin(),
            _ => 2.0 * (a / 2.0).tan(),
        };
        let k = s * self.focal / r;
        (x * k, y * k)
    }

    /// The position in the corrected image for a position in the file. `None` means that no
    /// position of the corrected image shows this point.
    pub fn corrected(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (mut u, mut v) = (x, y);
        for _ in 0..60 {
            let (a, b) = self.source(u, v);
            let (ex, ey) = (x - a, y - b);
            if ex * ex + ey * ey < 1e-20 {
                return Some((u, v));
            }
            // The derivatives come from small steps, which works for each projection.
            let e = 1e-6;
            let (ax, bx) = self.source(u + e, v);
            let (ay, by) = self.source(u, v + e);
            let (j00, j10, j01, j11) = ((ax - a) / e, (bx - b) / e, (ay - a) / e, (by - b) / e);
            let det = j00 * j11 - j01 * j10;
            if det <= 1e-6 || !det.is_finite() {
                return None;
            }
            let (du, dv) = ((ex * j11 - ey * j01) / det, (ey * j00 - ex * j10) / det);
            let l = (du * du + dv * dv).sqrt();
            let k = (0.5 / l.max(1e-12)).min(1.0);
            u += du * k;
            v += dv * k;
        }
        let (a, b) = self.source(u, v);
        ((a - x).abs() < 1e-6 && (b - y).abs() < 1e-6).then_some((u, v))
    }

    /// The factor that removes the vignetting at a position in the file.
    #[inline(always)]
    pub fn light(&self, r2: f64) -> f64 {
        let [a, b, c] = self.vignette;
        1.0 / (1.0 + r2 * (a + r2 * (b + r2 * c))).clamp(0.05, 20.0)
    }

    /// The size factors of the red and the blue image at a squared radius.
    #[inline(always)]
    pub fn channel_scale(&self, r2: f64) -> (f64, f64) {
        (1.0 + self.ca_red[0] + self.ca_red[1] * r2, 1.0 + self.ca_blue[0] + self.ca_blue[1] * r2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_correction_is_reversible() {
        let p = LensProfile { distortion: [-0.12, 0.03, 0.0], tangential: [0.002, -0.001], ..Default::default() };
        for proj in [Projection::Rectilinear, Projection::Equidistant, Projection::Equisolid, Projection::Stereographic] {
            let p = LensProfile { projection: proj, ..p.clone() };
            for (x, y) in [(0.0, 0.0), (0.3, -0.2), (0.8, 0.5), (-0.6, 0.7)] {
                let (a, b) = p.source(x, y);
                let (u, v) = p.corrected(a, b).unwrap();
                assert!((u - x).abs() < 1e-6 && (v - y).abs() < 1e-6, "{proj:?} {x} {y}");
            }
        }
        // A fisheye lens cannot show a point at 90 degrees or more in a perspective image.
        let fish = LensProfile { projection: Projection::Equidistant, focal: 0.6, ..Default::default() };
        assert!(fish.corrected(1.0, 0.0).is_none());
    }

    #[test]
    fn invalid_profiles_are_rejected() {
        assert!(LensProfile::default().validate().is_ok());
        for bad in [
            LensProfile { focal: 0.0, ..Default::default() },
            LensProfile { focal: f64::NAN, ..Default::default() },
            LensProfile { distortion: [9.0, 0.0, 0.0], ..Default::default() },
            LensProfile { ca_red: [f64::NAN, 0.0], ..Default::default() },
            LensProfile { name: "x".repeat(300), ..Default::default() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_light_correction_reverses_the_falloff() {
        let p = LensProfile { vignette: [-0.4, 0.05, 0.0], ..Default::default() };
        assert!((p.light(1.0) * (1.0 - 0.35) - 1.0).abs() < 1e-12 && p.light(0.0) == 1.0);
        assert_eq!(LensProfile::default().channel_scale(1.0), (1.0, 1.0));
    }
}
