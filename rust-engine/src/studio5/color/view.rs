//! The soft proof and the gamut warning of the canvas.

use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use super::builtin::{self, Loaded};
use super::icc::{Intent, Profile, Space};
use super::profiles::{self, Recent, cached};
use super::spaces::delta_e_2000;
use super::state::ProofTarget;
use super::transform::{GRID_NODES, Grid, Step, round_trip, to_lab};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio_pro3::ColorProfile;

/// What the canvas shows.
pub struct View {
    pub document: Loaded,
    pub target: Loaded,
    /// The colors of the target device are visible.
    pub proof: bool,
    pub warning: bool,
    pub intent: Intent,
    pub bpc: bool,
    pub simulate_paper: bool,
    pub simulate_black: bool,
    pub preserve_numbers: bool,
}

/// The view settings of the session. A change of `session.proof_profile` by the user interface
/// after the last setup has priority over the setup.
pub fn current(session: &StudioSession) -> View {
    let setup = &session.v5.color.proof;
    let mut v = View {
        document: profiles::document(session),
        target: match &setup.target {
            ProofTarget::Press => profiles::press(session),
            ProofTarget::Profile(b) => profiles::load(b).unwrap_or_else(|_| profiles::press(session)),
        },
        proof: setup.enabled,
        warning: session.gamut_warning,
        intent: setup.intent,
        bpc: setup.bpc,
        simulate_paper: setup.simulate_paper,
        simulate_black: setup.simulate_black,
        preserve_numbers: setup.preserve_numbers,
    };
    if session.proof_profile != setup.seen {
        let index = match session.proof_profile {
            ColorProfile::Srgb => None,
            ColorProfile::DisplayP3 => Some(builtin::DISPLAY_P3),
            ColorProfile::AdobeRgb => Some(builtin::ADOBE_RGB),
            ColorProfile::ProPhotoRgb => Some(builtin::PRO_PHOTO),
        };
        v.proof = index.is_some();
        if let Some(i) = index {
            v.target = builtin::get(i).clone();
            (v.intent, v.bpc) = (Intent::RelativeColorimetric, true);
            (v.simulate_paper, v.simulate_black, v.preserve_numbers) = (false, false, false);
        }
    }
    v.preserve_numbers &= v.target.profile.space == v.document.profile.space;
    v
}

type Key = ([u8; 16], [u8; 16], Intent, [bool; 6]);

/// The display color (channels 0 to 2) and the difference of the round trip through the target
/// (channel 3) for each document color.
fn table(v: &View) -> Result<Arc<Grid>, String> {
    static CACHE: Mutex<Recent<Key, Arc<Grid>>> = Mutex::new(Recent::new(8));
    let (doc, target): (&Profile, &Profile) = (&v.document.profile, &v.target.profile);
    let key = (
        doc.id,
        target.id,
        v.intent,
        [v.proof, v.warning, v.bpc, v.simulate_paper, v.simulate_black, v.preserve_numbers],
    );
    cached(&CACHE, key, || {
        let display = &builtin::get(builtin::SRGB).profile;
        let relative = Intent::RelativeColorimetric;
        // Absolute colors keep the tint of the paper. Without compensation, black stays gray.
        let (last, last_bpc) = if v.simulate_paper {
            (Intent::AbsoluteColorimetric, false)
        } else {
            (relative, !v.simulate_black)
        };
        let input = Step { profile: doc, intent: v.intent, bpc: v.bpc };
        let print = Step { profile: target, intent: v.intent, bpc: v.bpc };
        let read = Step { profile: target, intent: relative, bpc: last_bpc };
        let screen = Step { profile: display, intent: last, bpc: last_bpc };
        let shown = if !v.proof {
            profiles::between(doc, display, relative, true)?
        } else if v.preserve_numbers {
            profiles::transform(&[read, screen])?
        } else {
            profiles::transform(&[input, print, read, screen])?
        };
        let warning = if v.warning { Some((to_lab(doc, relative)?, round_trip(target, relative)?)) } else { None };
        let gray = doc.space == Space::Gray;
        Ok(Arc::new(Grid::new(GRID_NODES, |c| {
            let rgb = shown.rgb(c);
            let difference = warning.as_ref().map_or(0.0, |(lab, trip)| {
                let c = if gray { [0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2], 0.0, 0.0] } else { c };
                let a = lab.eval3(c);
                delta_e_2000(a, trip.eval3(a))
            });
            [rgb[0].clamp(0.0, 1.0) as f32, rgb[1].clamp(0.0, 1.0) as f32, rgb[2].clamp(0.0, 1.0) as f32, difference as f32]
        })))
    })
}

/// Changes the document colors to display colors. The display is sRGB.
pub fn apply(session: &StudioSession, mut s: Surface) -> Surface {
    let untagged = session.v5.color.document_profile.is_none();
    let setup = &session.v5.color.proof;
    if untagged && !setup.enabled && !session.gamut_warning && session.proof_profile == setup.seen {
        return s;
    }
    let v = current(session);
    if !v.proof && !v.warning {
        let display = &builtin::get(builtin::SRGB).profile;
        // The canvas must always show something, so a profile that fails gives the plain pixels.
        if let Ok(t) = profiles::between(&v.document.profile, display, Intent::RelativeColorimetric, true)
            && !t.is_identity()
        {
            let _ = t.rgba8(&mut s.data, false);
        }
        return s;
    }
    let Ok(grid) = table(&v) else { return s };
    let threshold = setup.threshold;
    let k = setup.warning_opacity.clamp(0.0, 1.0);
    let mark = setup.warning_color.map(|c| c as f32);
    s.data.par_chunks_mut(4 * 8192).for_each(|part| {
        for p in part.chunks_exact_mut(4) {
            let c = grid.eval([p[0], p[1], p[2]]);
            let marked = v.warning && c[3] > threshold && p[3] > 0;
            for i in 0..3 {
                let shown = c[i] * 255.0;
                p[i] = (if marked { shown + (mark[i] - shown) * k } else { shown } + 0.5) as u8;
            }
        }
    });
    s
}
