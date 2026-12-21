//! Panorama, HDR merge, focus stacking, lens correction, raw files and the Camera Raw filter.

use std::sync::LazyLock;

use serde_json::Value;

use super::params::{ParamSpec, Unit};
use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub mod align;
pub mod blend;
pub mod color;
pub mod commands;
pub mod develop;
pub mod fastmath;
pub mod lens;
pub mod linalg;
pub mod plane;
#[cfg(test)]
pub mod testkit;
pub mod warp;

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd("photo.autoSettings", "Camera Raw: Find Automatic Settings", "Filter", "Finds white balance and tone settings for the active layer without a change of the pixels"),
    cmd("filter.lensCorrection", "Lens Correction…", "Filter", "Corrects distortion, vignetting, color fringes and perspective with a lens profile or single values"),
    cmd("photo.lensProfiles", "Lens Profiles", "Filter", "Lists, adds, removes, imports and exports lens profiles"),
];

const OVERRIDES: &[&str] = &["filter.cameraRaw"];

/// The state of the photo area. The lens profiles and the last settings belong to the
/// application, so undo and a new document keep them.
#[derive(Clone, Default)]
pub struct State {
    pub lens_profiles: Vec<lens::LensProfile>,
    /// The settings of the last Camera Raw command, for a dialog that starts with them.
    pub last_develop: develop::DevelopParams,
}

impl AreaState for State {
    fn restore_from(&mut self, _snapshot: &Self) {}
}

const LENS: &[ParamSpec] = &[
    ParamSpec::text("profile", "Profile", ""),
    ParamSpec::float("removeDistortion", "Remove Distortion", Unit::None, -100.0, 100.0, 0.0),
    ParamSpec::float("removeVignette", "Remove Vignetting", Unit::None, -100.0, 100.0, 0.0),
    ParamSpec::bool("removeCa", "Remove Chromatic Aberration", false),
    ParamSpec::float("vertical", "Vertical Perspective", Unit::None, -100.0, 100.0, 0.0),
    ParamSpec::float("horizontal", "Horizontal Perspective", Unit::None, -100.0, 100.0, 0.0),
    ParamSpec::float("rotate", "Rotate", Unit::Degrees, -45.0, 45.0, 0.0),
    ParamSpec::bool("fillFrame", "Fill Frame", true),
];

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "photo"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        static NONE: LazyLock<Vec<ParamSpec>> = LazyLock::new(Vec::new);
        match id {
            "filter.cameraRaw" => develop::params::specs(),
            "filter.lensCorrection" => LENS,
            _ => &NONE,
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        match id {
            "filter.cameraRaw" => commands::camera_raw(session, params),
            "photo.autoSettings" => commands::auto_settings(session, params),
            "filter.lensCorrection" => commands::lens_correction(session, params),
            "photo.lensProfiles" => commands::lens_profiles(session, params),
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}
