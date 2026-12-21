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
pub mod exif;
pub mod fastmath;
pub mod focus;
pub mod hdr;
pub mod lens;
pub mod linalg;
pub mod merge;
#[cfg(test)]
mod merge_tests;
pub mod pano;
pub mod plane;
pub mod raw;
pub mod source;
#[cfg(test)]
pub mod testkit;
pub mod warp;

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd(
        "photo.autoSettings",
        "Camera Raw: Find Automatic Settings",
        "Filter",
        "Finds white balance and tone settings for the active layer without a change of the pixels",
    ),
    cmd(
        "filter.lensCorrection",
        "Lens Correction…",
        "Filter",
        "Corrects distortion, vignetting, color fringes and perspective with a lens profile or single values",
    ),
    cmd("photo.lensProfiles", "Lens Profiles", "Filter", "Lists, adds, removes, imports and exports lens profiles"),
    cmd("edit.autoAlignLayers", "Auto-Align Layers…", "Edit", "Moves and transforms layers so that the same content is at the same place"),
    cmd("edit.autoBlendLayers", "Auto-Blend Layers…", "Edit", "Adds layer masks that join a panorama or a focus stack"),
];

const OVERRIDES: &[&str] = &["filter.cameraRaw", "file.openRaw", "image.hdrMerge", "image.focusStack", "image.panoramaStitch"];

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

const PANORAMA: &[ParamSpec] = &[
    ParamSpec::choice("projection", "Projection", merge::PROJECTIONS, 0),
    ParamSpec::bool("blend", "Blend Images Together", true),
    ParamSpec::bool("exposure", "Equal Exposure", true),
    ParamSpec::bool("vignette", "Vignette Removal", false),
    ParamSpec::bool("crop", "Automatic Crop", false),
    ParamSpec::bool("fill", "Content-Aware Fill Transparent Areas", false),
    ParamSpec::choice("output", "Output", &["merged", "layers"], 0),
    ParamSpec::float("focal", "Focal Length (35 mm, 0 = Automatic)", Unit::None, 0.0, 3000.0, 0.0),
];

const HDR: &[ParamSpec] = &[
    ParamSpec::choice("method", "Method", &["radiance", "fusion"], 0),
    ParamSpec::choice("tone", "Tone Mapping", hdr::TONES, 0),
    ParamSpec::bool("align", "Align Images", true),
    ParamSpec::choice("deghost", "Remove Ghosts", &["none", "low", "medium", "high"], 2),
    ParamSpec::choice("response", "Camera Response", &["srgb", "estimate"], 0),
];

const FOCUS: &[ParamSpec] = &[
    ParamSpec::bool("align", "Align Images", true),
    ParamSpec::float("smoothing", "Smoothing", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::choice("output", "Output", &["merged", "layers"], 0),
];

const RAW: &[ParamSpec] = &[
    ParamSpec::file("path", "File", &["dng", "tif", "tiff", "nef", "arw", "rcraw"], false),
    ParamSpec::float("ev", "Exposure", Unit::None, -10.0, 10.0, 0.0),
    ParamSpec::float("warmth", "Warmth", Unit::None, -100.0, 100.0, 0.0),
    ParamSpec::choice("demosaic", "Demosaic", &["auto", "bilinear", "malvar"], 0),
    ParamSpec::bool("hotPixels", "Remove Hot Pixels", true),
    ParamSpec::bool("recoverHighlights", "Recover Highlights", true),
];

const ALIGN: &[ParamSpec] = &[
    ParamSpec::choice("projection", "Projection", merge::PROJECTIONS, 0),
    ParamSpec::float("focal", "Focal Length (35 mm, 0 = Automatic)", Unit::None, 0.0, 3000.0, 0.0),
];

const BLEND: &[ParamSpec] =
    &[ParamSpec::choice("mode", "Mode", &["auto", "panorama", "stack"], 0), ParamSpec::bool("seamless", "Seamless Tones and Colors", true)];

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
            "image.panoramaStitch" => PANORAMA,
            "image.hdrMerge" => HDR,
            "image.focusStack" => FOCUS,
            "file.openRaw" => RAW,
            "edit.autoAlignLayers" => ALIGN,
            "edit.autoBlendLayers" => BLEND,
            _ => &NONE,
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        // Without settings, these commands only open the dialog or return an error.
        if matches!(id, "filter.cameraRaw" | "filter.lensCorrection")
            && params.as_object().is_some_and(|m| !m.is_empty())
            && let Some(result) = super::smart::apply_as_smart_filter(session, id, params)
        {
            if result.is_ok() && id == "filter.cameraRaw" {
                session.v5.photo.last_develop = develop::DevelopParams::from_json(params)?.0;
            }
            return result;
        }
        match id {
            "filter.cameraRaw" => commands::camera_raw(session, params),
            "photo.autoSettings" => commands::auto_settings(session, params),
            "filter.lensCorrection" => commands::lens_correction(session, params),
            "photo.lensProfiles" => commands::lens_profiles(session, params),
            "image.panoramaStitch" => merge::panorama(session, params),
            "edit.autoAlignLayers" => merge::auto_align(session, params),
            "edit.autoBlendLayers" => merge::auto_blend(session, params),
            "image.hdrMerge" => hdr::command(session, params),
            "image.focusStack" => focus::command(session, params),
            "file.openRaw" => raw::open(session, params),
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}
