//! ICC profiles, color conversion, soft proof and gamut warning.
//!
//! [`profiles::document`] gives the profile of the pixels, and [`profiles::press`] the profile
//! for CMYK output. Other areas use [`to_press_cmyk`], [`from_press_cmyk`] and [`to_srgb`].

pub mod builtin;
pub mod commands;
pub mod curve;
pub mod display;
pub mod embed;
pub mod gamut;
pub mod icc;
pub mod ink;
pub mod manage;
pub mod names;
pub mod pipeline;
pub mod profiles;
pub mod spaces;
pub mod state;
#[cfg(test)]
mod tests;
pub mod transform;
pub mod view;
pub mod writer;

use std::sync::Arc;

use serde_json::Value;

pub use commands::COMMANDS;
pub use state::State;

use self::builtin::Loaded;
use self::icc::{Class, Intent, Profile, Space};
use self::state::Policy;
use self::writer::Version;
use super::params::{ParamSpec, Params};
use super::{Area, SaveRequest};
use crate::rt_core::color::ColorMode;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "color"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, params)
    }

    fn after_open(&self, session: &mut StudioSession, _name: &str, bytes: &[u8]) {
        // The area that opened the file can set the profile. Then this file has nothing to add.
        let set = session.v5.color.document_profile.take().or_else(|| session.v5.color.press_profile.take());
        let icc = set.or_else(|| embed::read(bytes).map(Arc::new));
        // A damaged profile must not stop the user from opening the image.
        if let Some(l) = icc.and_then(|b| profiles::load(&b).ok()) {
            adopt(session, l);
        }
    }

    fn after_encode(&self, session: &StudioSession, request: &SaveRequest, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        let p = Params(request.params);
        let wanted = if p.has("embedProfile") { Some(p.bool("embedProfile", true)?) } else { None };
        let color = &session.v5.color;
        let tagged = color.document_profile.is_some() || color.press_profile.is_some();
        if wanted == Some(false) || (wanted.is_none() && !tagged) {
            return Ok(bytes);
        }
        Ok(embed::write(bytes, |space| profile_for_file(session, space)))
    }
}

/// Uses the embedded profile of a file, as the policy of the color settings says.
fn adopt(session: &mut StudioSession, l: Loaded) {
    let space = l.profile.space;
    if l.profile.is_link() || !l.profile.can_read() {
        return;
    }
    let s = &session.v5.color.settings;
    let policy = match space {
        Space::Rgb => s.rgb_policy,
        Space::Gray => s.gray_policy,
        Space::Cmyk => s.cmyk_policy,
        _ => return,
    };
    if policy == Policy::Off {
        return;
    }
    if space == Space::Cmyk {
        // The decoder changed the ink values to RGB already. The profile is for the output.
        if policy == Policy::Preserve && l.profile.can_write() {
            session.v5.color.press_profile = Some(l.bytes);
        }
        return;
    }
    session.v5.color.document_profile = Some(l.bytes);
    if space == Space::Gray && session.color_mode == ColorMode::Rgb {
        session.color_mode = ColorMode::Gray;
    }
    if policy == Policy::Convert {
        let to = profiles::working(session, space);
        let s = &session.v5.color.settings;
        let o = manage::Options { intent: s.intent, bpc: s.bpc, dither: s.dither, flatten: false };
        let labels = session.history_labels.clone();
        // A profile that cannot convert leaves the document as the file has it.
        if to.profile.id != profiles::document(session).profile.id && manage::convert(session, &to, &o).is_ok() {
            session.past.clear();
            session.history_labels = labels;
            session.dirty = false;
        }
    }
}

/// The ICC bytes for a file with this color space. A gray file cannot hold an RGB profile, so
/// it gets the same curve in a gray profile, and the other way round.
fn profile_for_file(session: &StudioSession, space: Space) -> Option<Vec<u8>> {
    if space == Space::Cmyk {
        return Some(profiles::press(session).bytes.to_vec());
    }
    let l = profiles::document(session);
    let p: &Profile = &l.profile;
    if p.space == space {
        return Some(l.bytes.to_vec());
    }
    let name = format!("{} ({})", p.description, space.name());
    match (space, &p.matrix, &p.gray) {
        (Space::Gray, Some(m), _) => Some(writer::gray_profile(Version::V4, Class::Display, &name, &m.curves[1])),
        (Space::Rgb, _, Some(curve)) if p.pcs == Space::Xyz => writer::gray_as_rgb(&name, curve),
        _ => None,
    }
}

/// Converts straight-alpha pixels to 4 ink channels for print: cyan, magenta, yellow, black.
/// 0 is no ink and 255 is full ink. Transparent pixels become paper white. The press profile,
/// the intent and the black point compensation come from the color settings.
pub fn to_press_cmyk(session: &StudioSession, s: &Surface) -> Result<Vec<u8>, String> {
    let settings = &session.v5.color.settings;
    to_press_cmyk_with(session, s, settings.intent, settings.bpc)
}

/// The same as [`to_press_cmyk`] with another intent.
pub fn to_press_cmyk_with(session: &StudioSession, s: &Surface, intent: Intent, bpc: bool) -> Result<Vec<u8>, String> {
    let (from, to) = (profiles::document(session), profiles::press(session));
    let t = profiles::between(&from.profile, &to.profile, intent, bpc)?;
    if s.data.chunks_exact(4).all(|p| p[3] == 255) {
        return t.rgba8_to_cmyk8(&s.data);
    }
    let mut flat = s.data.clone();
    for p in flat.chunks_exact_mut(4) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
        p[3] = 255;
    }
    t.rgba8_to_cmyk8(&flat)
}

/// Converts ink values (0 is no ink) to opaque pixels in the document profile. `icc` is the
/// profile of the ink values. Without it, the function uses the press profile.
pub fn from_press_cmyk(session: &StudioSession, icc: Option<&[u8]>, data: &[u8]) -> Result<Vec<u8>, String> {
    let from = match icc {
        Some(b) => Loaded::new(b.to_vec())?,
        None => profiles::press(session),
    };
    let settings = &session.v5.color.settings;
    profiles::between(&from.profile, &profiles::document(session).profile, settings.intent, settings.bpc)?.cmyk8_to_rgba8(data)
}

/// Converts document pixels to sRGB, for a format or a program without color management.
pub fn to_srgb(session: &StudioSession, s: &mut Surface) -> Result<(), String> {
    let settings = &session.v5.color.settings;
    let to = &builtin::get(builtin::SRGB).profile;
    let t = profiles::between(&profiles::document(session).profile, to, settings.intent, settings.bpc)?;
    if t.is_identity() { Ok(()) } else { t.rgba8(&mut s.data, false) }
}

/// Gives a new document the working RGB space. A document in sRGB stays without a profile.
pub fn tag_new_document(session: &mut StudioSession) {
    let own = session.v5.color.settings.working_rgb.clone();
    session.v5.color.document_profile = own;
}

/// Applies the soft proof and the gamut warning to the pixels that the canvas shows.
pub fn apply_view(session: &StudioSession, s: Surface) -> Surface {
    view::apply(session, s)
}
