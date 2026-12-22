//! The last color step of the canvas: from the sRGB pixels of the view to the colors of one monitor.
//!
//! [`super::apply_view`] gives sRGB pixels, also with a soft proof. This step comes after it. The view keeps sRGB,
//! because the eyedropper, the histogram and the export need colors that do not depend on the monitor.

use std::sync::Arc;

use super::builtin;
use super::icc::{Intent, Profile, Space};
use super::profiles;
use super::transform::Transform;

/// The profile of a monitor, ready for pixels.
#[derive(Clone)]
pub struct Monitor {
    name: String,
    /// `None`: the monitor shows sRGB, so the pixels stay as they are.
    transform: Option<Arc<Transform>>,
}

impl Monitor {
    /// Reads the ICC data of a monitor. The transform is relative colorimetric with black point compensation. It comes
    /// from the cache if the program used a profile with the same content before.
    pub fn new(icc: &[u8]) -> Result<Monitor, String> {
        let p = Profile::parse(icc)?;
        if p.space != Space::Rgb || p.is_link() || !p.can_write() {
            return Err(format!("\"{}\" is not a profile for a monitor", p.description));
        }
        let view = &builtin::get(builtin::SRGB).profile;
        let t = profiles::between(view, &p, Intent::RelativeColorimetric, true)?;
        Ok(Monitor { name: p.description.clone(), transform: (!t.is_identity()).then_some(t) })
    }

    /// The name in the profile.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// True if the monitor shows sRGB pixels without a change.
    pub fn is_identity(&self) -> bool {
        self.transform.is_none()
    }

    /// Changes straight-alpha RGBA pixels in place, with all processor cores. The alpha channel stays. Profiles with
    /// curves and a matrix are exact in 8 bits. Profiles with tables use a grid with tetrahedral interpolation.
    pub fn apply(&self, rgba: &mut [u8]) {
        if let Some(t) = &self.transform {
            // The constructor made sure that both sides are RGB. This is the only possible error.
            let _ = t.rgba8(rgba, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::session::StudioSession;
    use serde_json::json;

    fn monitor(i: usize) -> Monitor {
        Monitor::new(&builtin::get(i).bytes).unwrap()
    }

    /// Many colors with all alpha values.
    fn pixels(n: u32) -> Vec<u8> {
        (0..n).flat_map(|i| [(i * 7) as u8, ((i * 31) >> 3) as u8, ((i * 113) >> 5) as u8, i as u8]).collect()
    }

    #[test]
    fn an_srgb_monitor_changes_no_pixel() {
        let m = monitor(builtin::SRGB);
        assert!(m.is_identity());
        assert_eq!(m.name(), "sRGB (RattleCraft)");
        let before = pixels(30_000);
        let mut px = before.clone();
        m.apply(&mut px);
        assert_eq!(px, before);
    }

    #[test]
    fn known_colors_and_the_alpha_channel() {
        // sRGB red in Display P3 is 0.9175, 0.2003, 0.1386 (CSS Color 4). sRGB green in Adobe RGB is 144, 255, 60.
        for (profile, color, want) in [
            (builtin::DISPLAY_P3, [255u8, 0, 0], [234u8, 51, 35]),
            (builtin::ADOBE_RGB, [0, 255, 0], [144, 255, 60]),
            (builtin::DISPLAY_P3, [255; 3], [255; 3]),
            (builtin::ADOBE_RGB, [0; 3], [0; 3]),
        ] {
            let mut px = [color[0], color[1], color[2], 77];
            monitor(profile).apply(&mut px);
            assert!((0..3).all(|k| px[k].abs_diff(want[k]) <= 1), "{color:?}: {px:?} is not {want:?}");
            assert_eq!(px[3], 77);
        }
    }

    #[test]
    fn the_monitor_step_agrees_with_convert_to_profile() {
        for (i, name) in [(builtin::DISPLAY_P3, "Display P3"), (builtin::ADOBE_RGB, "Adobe RGB compatible")] {
            for c in [[255u8, 128, 0], [10, 200, 90], [3, 5, 250], [128, 128, 128], [1, 2, 3], [250, 251, 252]] {
                let mut s = StudioSession::new_blank("t", 2, 2, Rgba8::new(c[0], c[1], c[2], 255));
                s.dispatch("edit.convertToProfile", &json!({"profile": name, "dither": false})).unwrap();
                let want = s.composite_output().data;
                let mut px = [c[0], c[1], c[2], 255];
                monitor(i).apply(&mut px);
                assert!((0..4).all(|k| px[k].abs_diff(want[k]) <= 1), "{name} {c:?}: {px:?} is not {:?}", &want[..4]);
            }
        }
    }

    #[test]
    fn a_large_tile_and_single_pixels_give_the_same_colors() {
        for i in [builtin::DISPLAY_P3, builtin::ADOBE_RGB] {
            let m = monitor(i);
            let before = pixels(40_000);
            let mut all = before.clone();
            m.apply(&mut all);
            for (a, b) in all.chunks_exact(4).zip(before.chunks_exact(4)).step_by(97) {
                let mut one = [b[0], b[1], b[2], b[3]];
                m.apply(&mut one);
                assert!((0..3).all(|k| a[k].abs_diff(one[k]) <= 1), "{b:?}: {a:?} is not {one:?}");
                assert_eq!(a[3], b[3]);
            }
        }
    }

    #[test]
    fn other_profiles_and_damaged_data_give_an_error() {
        for i in [builtin::GRAY_GAMMA, builtin::COATED] {
            assert!(Monitor::new(&builtin::get(i).bytes).is_err());
        }
        let good = &builtin::get(builtin::DISPLAY_P3).bytes;
        assert!(Monitor::new(&good[..good.len() / 2]).is_err());
        assert!(Monitor::new(&[]).is_err());
        monitor(builtin::DISPLAY_P3).apply(&mut []);
    }
}
