//! Adjustment layers and image adjustments with the complete Photoshop parameters.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::Value;

use super::Area;
use super::params::{ParamSpec, Unit};
use crate::session::{CommandSpec, StudioSession};

pub mod auto;
pub mod curve;
pub mod fields;
pub mod gradient;
pub mod layers;
pub mod local;
pub mod looks;
pub mod lut;
pub mod model;
pub mod pixels;
pub mod prepare;
pub mod presets;
pub mod simple;
pub mod state;
pub mod tone;

pub use model::Adjustment;
pub use prepare::prepare;
pub use state::State;

const NEW_LAYER: &str = "layer.newAdjustmentLayer.";
const IMAGE: &str = "image.adjustments.";

const fn layer(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Layer", shortcut: None, description }
}

const fn image(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Image", shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    layer("layer.adjustment.edit", "Edit Adjustment", "Change values of an adjustment layer: params (object), id, history (false during a drag)"),
    layer(
        "layer.adjustment.get",
        "Adjustment Values",
        "Return the type, the values and the parameter descriptions of an adjustment layer: id, table",
    ),
    layer("layer.adjustment.reset", "Reset Adjustment", "Set all values of an adjustment layer to their defaults: id"),
    layer(
        "layer.adjustment.auto",
        "Auto Adjustment…",
        "Calculate Levels, Curves, Brightness/Contrast or Black & White from the image below the layer",
    ),
    layer("layer.adjustment.sample", "Set Black, Gray or White Point…", "Set a point of Levels or Curves from a color, or from the image at x and y"),
    layer("layer.adjustment.clip", "Clip Adjustment to Layer Below", "Limit an adjustment to the layer below, or release it: on, id"),
    layer("layer.adjustment.viewPrevious", "View Previous Adjustment", "Show the look before the last edit, or the present look again: on, id"),
    layer("layer.adjustment.histogram", "Adjustment Histogram", "Return the histogram of the image below the layer and the curves as 256 values: id"),
    layer("layer.adjustment.exportLut", "Export Adjustment as Lookup Table…", "Write the adjustment into a .cube file"),
    layer("layer.adjustment.presets", "Adjustment Presets", "List the built-in presets and the saved presets: type"),
    layer("layer.adjustment.applyPreset", "Apply Adjustment Preset…", "Use a built-in preset or a saved preset for an adjustment layer"),
    layer("layer.adjustment.savePreset", "Save Adjustment Preset…", "Keep the values of an adjustment layer under a name"),
    layer("layer.adjustment.deletePreset", "Delete Adjustment Preset…", "Remove a saved preset"),
    layer("layer.adjustment.exportPresets", "Export Adjustment Presets…", "Write the saved presets into a JSON file: path, type"),
    layer("layer.adjustment.importPresets", "Import Adjustment Presets…", "Read presets from a JSON file"),
    image("image.adjustments.channelMixer", "Channel Mixer…", "Mix the red, green and blue channels into each output channel"),
    image("image.adjustments.colorLookup", "Color Lookup…", "Apply a built-in look, or a table from a .cube, .3dl or .look file"),
    image("image.adjustments.gradientMap", "Gradient Map…", "Map the luminosity to the colors of a gradient"),
    image("image.adjustments.selectiveColor", "Selective Color…", "Change the inks of nine color ranges"),
    image("image.adjustments.hdrToning", "HDR Toning…", "Tone mapping with four methods"),
    image("image.adjustments.matchColor", "Match Color…", "Give a layer the colors of another layer or of an image file"),
    image("image.adjustments.replaceColor", "Replace Color…", "Change the hue, saturation and lightness of the colors near one color"),
    image("image.adjustments.colorGrading", "Color Grading…", "Color wheels for shadows, midtones, highlights and the complete image"),
    image("image.adjustments.dehaze", "Dehaze…", "Remove haze, or add haze with a negative amount"),
    image("image.adjustments.clarity", "Clarity…", "Change the local contrast of the midtones"),
    image("image.adjustments.texture", "Texture…", "Change the contrast of medium details"),
];

const OVERRIDES: &[&str] = &[
    "layer.newAdjustmentLayer.brightnessContrast",
    "layer.newAdjustmentLayer.levels",
    "layer.newAdjustmentLayer.curves",
    "layer.newAdjustmentLayer.exposure",
    "layer.newAdjustmentLayer.vibrance",
    "layer.newAdjustmentLayer.hueSaturation",
    "layer.newAdjustmentLayer.colorBalance",
    "layer.newAdjustmentLayer.blackAndWhite",
    "layer.newAdjustmentLayer.photoFilter",
    "layer.newAdjustmentLayer.channelMixer",
    "layer.newAdjustmentLayer.colorLookup",
    "layer.newAdjustmentLayer.invert",
    "layer.newAdjustmentLayer.posterize",
    "layer.newAdjustmentLayer.threshold",
    "layer.newAdjustmentLayer.gradientMap",
    "layer.newAdjustmentLayer.selectiveColor",
    "image.adjustments.brightnessContrast",
    "image.adjustments.levels",
    "image.adjustments.curves",
    "image.adjustments.exposure",
    "image.adjustments.vibrance",
    "image.adjustments.hueSaturation",
    "image.adjustments.colorBalance",
    "image.adjustments.blackAndWhite",
    "image.adjustments.photoFilter",
    "image.adjustments.invert",
    "image.adjustments.posterize",
    "image.adjustments.threshold",
    "image.adjustments.desaturate",
    "image.adjustments.autoContrast",
    "image.adjustments.autoColor",
    "image.adjustments.equalize",
    "image.adjustments.curvesSpline",
    "image.adjustments.shadowsHighlights",
    "image.autoTone",
];

/// The parameters of the commands that use one of the 16 types, and of the layer commands.
static PARAMS: LazyLock<HashMap<String, Vec<ParamSpec>>> = LazyLock::new(|| {
    let list = |names: Vec<&'static str>| -> &'static [&'static str] { Vec::leak(names) };
    let clip = [pixels::AUTO[0], pixels::AUTO[1], ParamSpec::bool("snapMidtones", "Snap Neutral Midtones", false)];
    let mut out = HashMap::new();
    for (kind, _) in model::TYPES {
        let mut common = Vec::new();
        let names = presets::names(kind);
        if !names.is_empty() {
            common.push(ParamSpec::choice("preset", "Preset", list(["None"].into_iter().chain(names).collect()), 0));
        }
        match kind {
            "levels" | "curves" => {
                common.push(ParamSpec::choice("auto", "Auto", &auto::MODES, 0));
                common.extend(clip);
            }
            "brightnessContrast" | "blackAndWhite" => common.push(ParamSpec::bool("auto", "Auto", false)),
            _ => {}
        }
        common.extend_from_slice(fields::specs(kind));
        let layer = [ParamSpec::text("name", "Name", ""), ParamSpec::bool("clip", "Use Previous Layer to Create Clipping Mask", false)];
        out.insert(format!("{NEW_LAYER}{kind}"), layer.into_iter().chain(common.iter().copied()).collect());
        out.insert(format!("{IMAGE}{kind}"), common);
    }
    let id = ParamSpec::int("id", "Layer Id (0 = Active Layer)", Unit::None, 0, i32::MAX, 0);
    let name = ParamSpec::text("name", "Preset Name", "");
    let path = |save| ParamSpec::file("path", "File", &["json"], save);
    let types = ParamSpec::choice("type", "Type", list(model::TYPES.iter().map(|t| t.0).collect()), 0);
    let mut add = |command: &str, specs: Vec<ParamSpec>| {
        out.insert(format!("layer.adjustment.{command}"), specs);
    };
    let mode = ParamSpec::choice("mode", "Algorithm", list(auto::MODES[1..].to_vec()), auto::MODES.len() - 2);
    add("auto", [mode].into_iter().chain(clip).chain([id]).collect());
    let position = |key, label| ParamSpec::int(key, label, Unit::Pixels, 0, i32::MAX, 0);
    let point = ParamSpec::choice("point", "Point", &["black", "gray", "white"], 0);
    add("sample", vec![point, ParamSpec::color("color", "Color", [0; 3]), position("x", "X"), position("y", "Y"), id]);
    let size = ParamSpec::int("size", "Grid Points", Unit::None, 2, 129, 33);
    add("exportLut", vec![size, ParamSpec::text("title", "Title", ""), ParamSpec::file("path", "File", &["cube"], true), id]);
    add("applyPreset", vec![name, id]);
    add("savePreset", vec![name, id]);
    add("deletePreset", vec![name, types]);
    add("exportPresets", vec![path(true)]);
    add("importPresets", vec![path(false)]);
    out
});

/// The prepared form of one adjustment: tables and constants that are ready for fast use.
///
/// All methods calculate the same formula in 32-bit floating point. A result can be above 1. A
/// document with 8 or 16 bits per channel must clip it, and a document with 32 bits keeps it.
pub trait PixelAdjustment: Send + Sync {
    /// Changes one straight RGB color. The values use the transfer curve of documents with 8 and
    /// 16 bits per channel (sRGB). The range 0..1 is nominal, and larger values are possible.
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3];

    /// The same adjustment for a color in linear light. Documents with 32 bits per channel store
    /// linear light.
    #[inline(always)]
    fn apply_linear(&self, rgb: [f32; 3]) -> [f32; 3] {
        let t = tone::transfer();
        t.decode3(self.apply(t.encode3(rgb)))
    }

    /// True if the adjustment changes no color. The caller can then skip it.
    fn is_identity(&self) -> bool {
        false
    }

    /// True if [`PixelAdjustment::apply_row_u8`] adds noise below one 8-bit step.
    fn dither(&self) -> bool {
        false
    }

    /// Changes straight RGBA values. The alpha stays. Each pixel has the result of
    /// [`PixelAdjustment::apply`], but this function needs only one virtual call for the row.
    fn apply_row(&self, row: &mut [f32]) {
        for p in row.chunks_exact_mut(4) {
            [p[0], p[1], p[2]] = self.apply([p[0], p[1], p[2]]);
        }
    }

    /// The same as [`PixelAdjustment::apply_row`] for linear light.
    fn apply_row_linear(&self, row: &mut [f32]) {
        for p in row.chunks_exact_mut(4) {
            [p[0], p[1], p[2]] = self.apply_linear([p[0], p[1], p[2]]);
        }
    }

    /// Changes straight RGBA bytes. `x` and `y` are the document position of the first pixel.
    /// They select the noise of an adjustment with dither.
    fn apply_row_u8(&self, row: &mut [u8], x: u32, y: u32) {
        let dither = self.dither();
        for (i, p) in row.chunks_exact_mut(4).enumerate() {
            let c = self.apply(tone::unit3([p[0], p[1], p[2]]));
            if dither {
                let noise = |c| tone::dither_noise(x.wrapping_add(i as u32), y, c);
                for (k, v) in c.into_iter().enumerate() {
                    p[k] = tone::to_byte_dithered(v, noise(k as u32));
                }
            } else {
                [p[0], p[1], p[2]] = c.map(tone::to_byte);
            }
        }
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "adjust"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        pixels::specs(id).or_else(|| PARAMS.get(id).map(Vec::as_slice)).unwrap_or(&[])
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        if let Some(kind) = id.strip_prefix(NEW_LAYER) {
            layers::create(session, kind, params)
        } else if id.starts_with("layer.adjustment.") {
            layers::dispatch(session, id, params)
        } else if let Some(result) = super::smart::apply_as_smart_filter(session, id, params) {
            result
        } else {
            pixels::dispatch(session, id, params)
        }
    }
}

#[cfg(test)]
mod tests;
