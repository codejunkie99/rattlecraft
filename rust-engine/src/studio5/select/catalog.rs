//! The command list of the selection area and the parameters of each command.

use super::channels::{MODES, RESULTS, SAVE_NAMES, SPLIT_TO};
use super::fill::{CONTENTS, POSITIONS};
use super::mask::COMBINE_NAMES;
use super::morph::MAX_RADIUS;
use super::range::PRESETS;
use super::refine::OUTPUTS;
use super::shapes::STYLES;
use super::sources::TONES;
use super::wand::SAMPLE_SIZES;
use crate::session::CommandSpec;
use crate::studio5::params::{ParamSpec, Unit};

const fn command(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Select", shortcut: None, description }
}

/// New commands. The commands of the base catalog are in [`OVERRIDES`].
pub const COMMANDS: &[CommandSpec] = &[
    command("select.info", "Selection Information", "Bounds, number of pixels and area of the selection"),
    CommandSpec {
        id: "select.reselect",
        label: "Reselect",
        menu: "Select",
        shortcut: Some("Cmd+Shift+D"),
        description: "Select the last selection again",
    },
    command("select.singleRow", "Single Row Marquee…", "Select one row of pixels (y)"),
    command("select.singleColumn", "Single Column Marquee…", "Select one column of pixels (x)"),
    command("select.lasso", "Lasso", "Select the area inside a line drawn by hand (points)"),
    command("select.polygonalLasso", "Polygonal Lasso", "Select a polygon (points)"),
    command("select.magneticLasso", "Magnetic Lasso", "Select an area with a line that follows the edges near the given points"),
    command("select.move", "Move Selection…", "Move the selection by whole pixels (dx, dy)"),
    command("select.transformSelection", "Transform Selection…", "Scale, rotate, skew or distort the selection, not the pixels"),
    CommandSpec {
        id: "select.allLayers",
        label: "All Layers",
        menu: "Select",
        shortcut: Some("Cmd+Opt+A"),
        description: "Mark all layers that can move",
    },
    command("select.deselectLayers", "Deselect Layers", "Remove the marks of all layers"),
    command("select.layerTransparency", "Load Layer Transparency…", "Select the opaque pixels of a layer"),
    command("select.layerMask", "Load Layer Mask…", "Select the area that a layer mask shows"),
    command("select.fromChannel", "Selection from Channel…", "Select with a color channel, the luminosity or a saved channel"),
    command("select.fromPath", "Selection from Path…", "Select the inside of a path"),
    command("select.luminosity", "Luminosity Mask…", "Select the lights, the darks or the midtones in levels"),
    command("select.focusArea", "Focus Area…", "Select the sharp part of the image with rules about its edges"),
    command("select.sky", "Sky (rules)…", "Select the sky with rules about color and texture, without a neural network"),
    command("select.saveSelection", "Save Selection…", "Save the selection to a new channel, or combine it with a channel"),
    command("select.loadSelection", "Load Selection…", "Load a saved channel as the selection"),
    other("channels.duplicate", "Duplicate Channel…", "Window", "Copy a saved channel"),
    other("channels.delete", "Delete Channel", "Window", "Delete a saved channel"),
    other("channels.rename", "Rename Channel…", "Window", "Change the name of a saved channel"),
    other("channels.invert", "Invert Channel", "Window", "Invert a saved channel"),
    other("channels.newSpot", "New Spot Channel…", "Window", "Make a channel for a spot ink from the selection"),
    other("channels.spotOptions", "Spot Channel Options…", "Window", "Change the color and the solidity of a spot ink"),
    other("channels.split", "Split Channels", "Window", "Make gray layers or channels from red, green and blue"),
    other("channels.merge", "Merge Channels…", "Window", "Make a color layer from three gray layers or channels"),
    other("image.applyImage", "Apply Image…", "Image", "Blend an image or a channel with the active layer"),
    other("image.calculations", "Calculations…", "Image", "Blend two channels to a new channel, a selection or a layer"),
    other("edit.stroke", "Stroke…", "Edit", "Draw a line along the edge of the selection"),
];

const fn other(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const OVERRIDES: &[&str] = &[
    "select.all",
    "select.deselect",
    "select.inverse",
    "select.rect",
    "select.ellipse",
    "select.modify.expand",
    "select.modify.contract",
    "select.modify.feather",
    "select.modify.smooth",
    "select.modify.border",
    "select.magicWand",
    "select.quickSelect",
    "select.grow",
    "select.similar",
    "select.colorRange",
    "select.selectAndMask",
    "select.saveToAlpha",
    "select.loadFromAlpha",
    "edit.fill",
];

pub const FILL_RULES: &[&str] = &["nonZero", "evenOdd"];

use Unit::{Degrees, None as NoUnit, Percent, Pixels};

const LIMIT: f32 = 32768.0;
const MODE: ParamSpec = ParamSpec::choice("mode", "Mode", COMBINE_NAMES, 0);
const FEATHER: ParamSpec = ParamSpec::float("feather", "Feather", Pixels, 0.0, 1000.0, 0.0);
const ANTI_ALIAS: ParamSpec = ParamSpec::bool("antiAlias", "Anti-alias", true);
const AT_BOUNDS: ParamSpec = ParamSpec::bool("applyAtCanvasBounds", "Apply effect at canvas bounds", false);

const ALL_LAYERS: ParamSpec = ParamSpec::bool("sampleAllLayers", "Sample all layers", true);
const SAMPLE_SIZE: ParamSpec = ParamSpec::choice("sampleSize", "Sample size", SAMPLE_SIZES, 0);

const INVERT: ParamSpec = ParamSpec::bool("invert", "Invert", false);
const LAYER: ParamSpec = ParamSpec::text("layer", "Layer", "");
const SOURCE: ParamSpec = ParamSpec::text("source", "Source", "merged");
const CHANNEL: ParamSpec = ParamSpec::text("channel", "Channel", "");
const OPACITY: ParamSpec = ParamSpec::float("opacity", "Opacity", Percent, 0.0, 100.0, 100.0);
const SCALE: ParamSpec = ParamSpec::float("scale", "Scale (add and subtract)", NoUnit, 1.0, 2.0, 1.0);
const OFFSET: ParamSpec = ParamSpec::float("offset", "Offset (add and subtract)", NoUnit, -255.0, 255.0, 0.0);
const PRESERVE: ParamSpec = ParamSpec::bool("preserveTransparency", "Preserve transparency", false);

const MARQUEE: &[ParamSpec] = &[
    ParamSpec::float("x", "X", Pixels, -LIMIT, LIMIT, 0.0),
    ParamSpec::float("y", "Y", Pixels, -LIMIT, LIMIT, 0.0),
    ParamSpec::float("w", "Width (0 = half of the canvas)", Pixels, 0.0, LIMIT, 0.0),
    ParamSpec::float("h", "Height (0 = half of the canvas)", Pixels, 0.0, LIMIT, 0.0),
    ParamSpec::choice("style", "Style", STYLES, 0),
    ParamSpec::float("ratioW", "Ratio or size, width", NoUnit, 0.001, LIMIT, 1.0),
    ParamSpec::float("ratioH", "Ratio or size, height", NoUnit, 0.001, LIMIT, 1.0),
    ParamSpec::bool("fromCenter", "X and Y are the center", false),
    MODE,
    FEATHER,
    ANTI_ALIAS,
];

const LASSO: &[ParamSpec] = &[ParamSpec::choice("fillRule", "Fill rule", FILL_RULES, 0), MODE, FEATHER, ANTI_ALIAS];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "select.rect" | "select.ellipse" => MARQUEE,
        "select.singleRow" => const { &[ParamSpec::int("y", "Row", Pixels, 0, 16383, 0), MODE, FEATHER] },
        "select.singleColumn" => const { &[ParamSpec::int("x", "Column", Pixels, 0, 16383, 0), MODE, FEATHER] },
        "select.lasso" | "select.polygonalLasso" => LASSO,
        "select.modify.expand" => const { &[ParamSpec::float("radius", "Expand by", Pixels, 0.0, MAX_RADIUS, 4.0)] },
        "select.modify.contract" => const { &[ParamSpec::float("radius", "Contract by", Pixels, 0.0, MAX_RADIUS, 4.0), AT_BOUNDS] },
        "select.modify.feather" => const { &[ParamSpec::float("radius", "Feather radius", Pixels, 0.0, 1000.0, 5.0), AT_BOUNDS] },
        "select.modify.smooth" => const { &[ParamSpec::float("radius", "Sample radius", Pixels, 0.0, MAX_RADIUS, 3.0), AT_BOUNDS] },
        "select.modify.border" => {
            const { &[ParamSpec::float("width", "Width", Pixels, 1.0, 400.0, 6.0), ParamSpec::bool("soft", "Soft edges", false), AT_BOUNDS] }
        }
        "select.move" => {
            const { &[ParamSpec::int("dx", "Horizontal", Pixels, -32768, 32768, 0), ParamSpec::int("dy", "Vertical", Pixels, -32768, 32768, 0)] }
        }
        "select.transformSelection" => {
            const {
                &[
                    ParamSpec::float("dx", "Horizontal", Pixels, -LIMIT, LIMIT, 0.0),
                    ParamSpec::float("dy", "Vertical", Pixels, -LIMIT, LIMIT, 0.0),
                    ParamSpec::float("scaleX", "Width", Percent, -10000.0, 10000.0, 100.0),
                    ParamSpec::float("scaleY", "Height", Percent, -10000.0, 10000.0, 100.0),
                    ParamSpec::float("rotate", "Angle", Degrees, -3600.0, 3600.0, 0.0),
                    ParamSpec::float("skewX", "Horizontal skew", Degrees, -85.0, 85.0, 0.0),
                    ParamSpec::float("skewY", "Vertical skew", Degrees, -85.0, 85.0, 0.0),
                ]
            }
        }
        "select.magicWand" => {
            const {
                &[
                    ParamSpec::int("x", "X", Pixels, 0, 16383, 0),
                    ParamSpec::int("y", "Y", Pixels, 0, 16383, 0),
                    ParamSpec::int("tolerance", "Tolerance", NoUnit, 0, 255, 28),
                    ParamSpec::bool("contiguous", "Contiguous", true),
                    ANTI_ALIAS,
                    SAMPLE_SIZE,
                    ALL_LAYERS,
                    MODE,
                ]
            }
        }
        "select.quickSelect" => {
            const {
                &[
                    ParamSpec::float("x", "X", Pixels, -LIMIT, LIMIT, 0.0),
                    ParamSpec::float("y", "Y", Pixels, -LIMIT, LIMIT, 0.0),
                    ParamSpec::float("radius", "Brush radius", Pixels, 0.5, 2500.0, 15.0),
                    ParamSpec::bool("autoEnhance", "Auto-enhance", true),
                    ALL_LAYERS,
                    MODE,
                ]
            }
        }
        "select.grow" | "select.similar" => const { &[ParamSpec::int("tolerance", "Tolerance", NoUnit, 0, 255, 32), ANTI_ALIAS, ALL_LAYERS] },
        "select.magneticLasso" => {
            const {
                &[
                    ParamSpec::float("width", "Width", Pixels, 1.0, 256.0, 10.0),
                    ParamSpec::float("contrast", "Edge contrast", Percent, 1.0, 100.0, 10.0),
                    ParamSpec::float("frequency", "Frequency", NoUnit, 0.0, 100.0, 57.0),
                    ALL_LAYERS,
                    MODE,
                    FEATHER,
                    ANTI_ALIAS,
                ]
            }
        }
        "select.colorRange" => {
            const {
                &[
                    ParamSpec::choice("select", "Select", PRESETS, 0),
                    ParamSpec::color("color", "Sampled color", [0, 0, 0]),
                    ParamSpec::float("fuzziness", "Fuzziness", NoUnit, 0.0, 255.0, 45.0),
                    ParamSpec::float("toneFuzziness", "Fuzziness of tones", Percent, 0.0, 100.0, 20.0),
                    ParamSpec::float("highlightsFrom", "Highlights from", NoUnit, 0.0, 255.0, 190.0),
                    ParamSpec::float("midtonesFrom", "Midtones from", NoUnit, 0.0, 255.0, 105.0),
                    ParamSpec::float("midtonesTo", "Midtones to", NoUnit, 0.0, 255.0, 150.0),
                    ParamSpec::float("shadowsTo", "Shadows to", NoUnit, 0.0, 255.0, 65.0),
                    ParamSpec::bool("localized", "Localized color clusters", false),
                    ParamSpec::float("clusterRange", "Range", Percent, 0.0, 100.0, 100.0),
                    ParamSpec::bool("invert", "Invert", false),
                    SAMPLE_SIZE,
                    ALL_LAYERS,
                    MODE,
                ]
            }
        }
        "select.layerTransparency" | "select.layerMask" => const { &[LAYER, INVERT, MODE] },
        "select.fromChannel" => const { &[SOURCE, ParamSpec::text("channel", "Channel", "luminosity"), INVERT, MODE] },
        "select.fromPath" => {
            const { &[ParamSpec::text("path", "Path", ""), ParamSpec::choice("fillRule", "Fill rule", FILL_RULES, 0), MODE, FEATHER, ANTI_ALIAS] }
        }
        "select.luminosity" => {
            const { &[ParamSpec::choice("tones", "Tones", TONES, 0), ParamSpec::int("level", "Level", NoUnit, 1, 16, 1), INVERT, ALL_LAYERS, MODE] }
        }
        "select.selectAndMask" => {
            const {
                &[
                    ParamSpec::float("radius", "Edge radius", Pixels, 0.0, 250.0, 0.0),
                    ParamSpec::bool("smartRadius", "Smart radius", false),
                    ParamSpec::float("smooth", "Smooth", NoUnit, 0.0, 100.0, 0.0),
                    ParamSpec::float("feather", "Feather", Pixels, 0.0, 1000.0, 0.0),
                    ParamSpec::float("contrast", "Contrast", Percent, 0.0, 100.0, 0.0),
                    ParamSpec::float("shiftEdge", "Shift edge", Percent, -100.0, 100.0, 0.0),
                    ParamSpec::bool("decontaminate", "Decontaminate colors", false),
                    ParamSpec::float("decontaminateAmount", "Amount", Percent, 0.0, 100.0, 100.0),
                    ParamSpec::choice("output", "Output to", OUTPUTS, 0),
                    ParamSpec::text("name", "Name of the new layer", ""),
                    ParamSpec::file("path", "File of the new document", &["png"], true),
                    ALL_LAYERS,
                ]
            }
        }
        "select.focusArea" => {
            const {
                &[
                    ParamSpec::float("range", "In-focus range (0 = automatic)", Pixels, 0.0, 8.0, 0.0),
                    ParamSpec::float("noise", "Image noise level (0 = automatic)", NoUnit, 0.0, 50.0, 0.0),
                    ParamSpec::bool("softenEdge", "Soften edge", true),
                    ALL_LAYERS,
                    MODE,
                ]
            }
        }
        "select.sky" => const { &[ParamSpec::bool("softenEdge", "Soften edge", true), ALL_LAYERS, MODE] },
        "select.saveSelection" => {
            const { &[ParamSpec::text("name", "Name", ""), CHANNEL, ParamSpec::choice("operation", "Operation", SAVE_NAMES, 0)] }
        }
        "select.loadSelection" => const { &[CHANNEL, INVERT, MODE] },
        "select.saveToAlpha" => const { &[ParamSpec::text("name", "Name", "")] },
        "select.loadFromAlpha" => const { &[ParamSpec::int("index", "Channel number from 0", NoUnit, 0, 55, 0), INVERT, MODE] },
        "channels.duplicate" => const { &[CHANNEL, ParamSpec::text("name", "Name", ""), INVERT] },
        "channels.delete" | "channels.invert" => const { &[CHANNEL] },
        "channels.rename" => const { &[CHANNEL, ParamSpec::text("name", "Name", "")] },
        "channels.newSpot" => {
            const {
                &[
                    ParamSpec::text("name", "Name", ""),
                    ParamSpec::color("color", "Ink color", [255, 0, 0]),
                    ParamSpec::int("solidity", "Solidity", Percent, 0, 100, 0),
                ]
            }
        }
        "channels.spotOptions" => {
            const { &[CHANNEL, ParamSpec::color("color", "Ink color", [255, 0, 0]), ParamSpec::int("solidity", "Solidity", Percent, 0, 100, 0)] }
        }
        "channels.split" => const { &[SOURCE, ParamSpec::choice("to", "Result", SPLIT_TO, 0)] },
        "channels.merge" => {
            const {
                &[
                    ParamSpec::text("red", "Red", "Red"),
                    ParamSpec::text("green", "Green", "Green"),
                    ParamSpec::text("blue", "Blue", "Blue"),
                    ParamSpec::text("name", "Name", ""),
                ]
            }
        }
        "image.applyImage" => {
            const {
                &[
                    SOURCE,
                    ParamSpec::text("channel", "Channel", "rgb"),
                    INVERT,
                    ParamSpec::choice("blendMode", "Blending", MODES, 3),
                    OPACITY,
                    SCALE,
                    OFFSET,
                    PRESERVE,
                    ParamSpec::text("maskSource", "Mask image", ""),
                    ParamSpec::text("maskChannel", "Mask channel", ""),
                    ParamSpec::bool("maskInvert", "Invert the mask", false),
                ]
            }
        }
        "image.calculations" => {
            const {
                &[
                    ParamSpec::text("source1", "Source 1", "merged"),
                    ParamSpec::text("channel1", "Channel 1", "luminosity"),
                    ParamSpec::bool("invert1", "Invert source 1", false),
                    ParamSpec::text("source2", "Source 2", "merged"),
                    ParamSpec::text("channel2", "Channel 2", "luminosity"),
                    ParamSpec::bool("invert2", "Invert source 2", false),
                    ParamSpec::choice("blendMode", "Blending", MODES, 3),
                    OPACITY,
                    SCALE,
                    OFFSET,
                    ParamSpec::text("maskSource", "Mask image", ""),
                    ParamSpec::text("maskChannel", "Mask channel", ""),
                    ParamSpec::bool("maskInvert", "Invert the mask", false),
                    ParamSpec::choice("result", "Result", RESULTS, 0),
                    ParamSpec::text("name", "Name", ""),
                ]
            }
        }
        "edit.fill" => {
            const {
                &[
                    ParamSpec::choice("contents", "Contents", CONTENTS, 0),
                    ParamSpec::color("color", "Color", [0, 0, 0]),
                    ParamSpec::text("pattern", "Pattern", ""),
                    ParamSpec::int("patternX", "Pattern position X", Pixels, -32768, 32768, 0),
                    ParamSpec::int("patternY", "Pattern position Y", Pixels, -32768, 32768, 0),
                    ParamSpec::int("historyStep", "History state from 0", NoUnit, 0, 1000, 0),
                    ParamSpec::choice("blendMode", "Mode", MODES, 0),
                    OPACITY,
                    PRESERVE,
                ]
            }
        }
        "edit.stroke" => {
            const {
                &[
                    ParamSpec::float("width", "Width", Pixels, 0.1, 500.0, 3.0),
                    ParamSpec::color("color", "Color", [0, 0, 0]),
                    ParamSpec::choice("position", "Location", POSITIONS, 1),
                    ParamSpec::choice("blendMode", "Mode", MODES, 0),
                    OPACITY,
                    PRESERVE,
                ]
            }
        }
        _ => &[],
    }
}
