//! Color settings, proof setup and the profiles of the document.

use std::sync::Arc;

use super::builtin;
use super::icc::Intent;
use crate::rt_core::doc::Document;
use crate::studio5::{AreaState, Chunk};
use crate::studio_pro3::ColorProfile;

/// What happens when a file has another profile than the working space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Policy {
    /// The document keeps its profile and its pixels.
    #[default]
    Preserve,
    /// The pixels change to the working space.
    Convert,
    /// The document gets no profile.
    Off,
}

impl Policy {
    pub const NAMES: &'static [&'static str] = &["preserve", "convertToWorking", "off"];

    pub fn from_index(i: usize) -> Policy {
        [Policy::Preserve, Policy::Convert, Policy::Off][i.min(2)]
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// Application settings. They stay when another document opens.
#[derive(Clone, Debug)]
pub struct Settings {
    /// ICC bytes of the working spaces. `None` means sRGB, gray gamma 2.2, and the built-in
    /// press profile.
    pub working_rgb: Option<Arc<Vec<u8>>>,
    pub working_gray: Option<Arc<Vec<u8>>>,
    pub working_cmyk: Option<Arc<Vec<u8>>>,
    pub rgb_policy: Policy,
    pub gray_policy: Policy,
    pub cmyk_policy: Policy,
    /// Default values for conversions.
    pub intent: Intent,
    pub bpc: bool,
    pub dither: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            working_rgb: None,
            working_gray: None,
            working_cmyk: None,
            rgb_policy: Policy::Preserve,
            gray_policy: Policy::Preserve,
            cmyk_policy: Policy::Preserve,
            intent: Intent::RelativeColorimetric,
            bpc: true,
            dither: true,
        }
    }
}

/// The device that the soft proof shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ProofTarget {
    /// The press profile of the document.
    #[default]
    Press,
    /// ICC bytes of another profile.
    Profile(Arc<Vec<u8>>),
}

/// The settings of the soft proof and of the gamut warning. They change only the view.
#[derive(Clone, Debug, PartialEq)]
pub struct Proof {
    /// Proof Colors is on.
    pub enabled: bool,
    pub target: ProofTarget,
    pub intent: Intent,
    pub bpc: bool,
    pub simulate_paper: bool,
    pub simulate_black: bool,
    /// Send the numbers of the document to the device without a conversion.
    pub preserve_numbers: bool,
    pub warning_color: [u8; 3],
    /// 0..1
    pub warning_opacity: f32,
    /// The warning shows a color when its CIEDE2000 difference is larger than this value.
    pub threshold: f32,
    /// `session.proof_profile` at the time of the setup. The user interface can change that
    /// field without a command, and the newer selection has priority.
    pub seen: ColorProfile,
}

impl Default for Proof {
    fn default() -> Self {
        Self {
            enabled: false,
            target: ProofTarget::Press,
            intent: Intent::RelativeColorimetric,
            bpc: true,
            simulate_paper: false,
            simulate_black: false,
            preserve_numbers: false,
            warning_color: [148, 163, 184],
            warning_opacity: 1.0,
            threshold: 2.0,
            seen: ColorProfile::Srgb,
        }
    }
}

#[derive(Clone, Default)]
pub struct State {
    /// ICC bytes of the document profile, for the color space RGB or gray. `None` means that the
    /// document has no profile. Its colors are sRGB then.
    pub document_profile: Option<Arc<Vec<u8>>>,
    /// ICC bytes of the press profile of this document, for the color space CMYK. `None` means
    /// the working CMYK space of the color settings.
    pub press_profile: Option<Arc<Vec<u8>>>,
    pub settings: Settings,
    pub proof: Proof,
}

const DOCUMENT_CHUNK: &str = "profile";
const PRESS_CHUNK: &str = "press";

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.document_profile = None;
        self.press_profile = None;
        self.proof.enabled = false;
        self.proof.seen = ColorProfile::Srgb;
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.document_profile = snapshot.document_profile.clone();
        self.press_profile = snapshot.press_profile.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let chunk = |name: &str, p: &Option<Arc<Vec<u8>>>| p.as_ref().map(|b| Chunk::new(name, b.to_vec()));
        [chunk(DOCUMENT_CHUNK, &self.document_profile), chunk(PRESS_CHUNK, &self.press_profile)].into_iter().flatten().collect()
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        for c in chunks {
            let slot = match c.name.as_str() {
                DOCUMENT_CHUNK => &mut self.document_profile,
                PRESS_CHUNK => &mut self.press_profile,
                _ => continue,
            };
            *slot = Some(builtin::Loaded::new(c.data.clone())?.bytes);
        }
        Ok(())
    }
}
