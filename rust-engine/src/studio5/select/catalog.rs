//! The command list of the selection area and the parameters of each command.

use super::mask::COMBINE_NAMES;
use super::morph::MAX_RADIUS;
use super::range::PRESETS;
use super::shapes::STYLES;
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
];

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
    "select.grow",
    "select.similar",
    "select.colorRange",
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
        "select.modify.contract" => {
            const { &[ParamSpec::float("radius", "Contract by", Pixels, 0.0, MAX_RADIUS, 4.0), AT_BOUNDS] }
        }
        "select.modify.feather" => {
            const { &[ParamSpec::float("radius", "Feather radius", Pixels, 0.0, 1000.0, 5.0), AT_BOUNDS] }
        }
        "select.modify.smooth" => {
            const { &[ParamSpec::float("radius", "Sample radius", Pixels, 0.0, MAX_RADIUS, 3.0), AT_BOUNDS] }
        }
        "select.modify.border" => const {
            &[
                ParamSpec::float("width", "Width", Pixels, 1.0, 400.0, 6.0),
                ParamSpec::bool("soft", "Soft edges", false),
                AT_BOUNDS,
            ]
        },
        "select.move" => const {
            &[
                ParamSpec::int("dx", "Horizontal", Pixels, -32768, 32768, 0),
                ParamSpec::int("dy", "Vertical", Pixels, -32768, 32768, 0),
            ]
        },
        "select.transformSelection" => const {
            &[
                ParamSpec::float("dx", "Horizontal", Pixels, -LIMIT, LIMIT, 0.0),
                ParamSpec::float("dy", "Vertical", Pixels, -LIMIT, LIMIT, 0.0),
                ParamSpec::float("scaleX", "Width", Percent, -10000.0, 10000.0, 100.0),
                ParamSpec::float("scaleY", "Height", Percent, -10000.0, 10000.0, 100.0),
                ParamSpec::float("rotate", "Angle", Degrees, -3600.0, 3600.0, 0.0),
                ParamSpec::float("skewX", "Horizontal skew", Degrees, -85.0, 85.0, 0.0),
                ParamSpec::float("skewY", "Vertical skew", Degrees, -85.0, 85.0, 0.0),
            ]
        },
        "select.magicWand" => const {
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
        },
        "select.grow" | "select.similar" => {
            const { &[ParamSpec::int("tolerance", "Tolerance", NoUnit, 0, 255, 32), ANTI_ALIAS, ALL_LAYERS] }
        }
        "select.magneticLasso" => const {
            &[
                ParamSpec::float("width", "Width", Pixels, 1.0, 256.0, 10.0),
                ParamSpec::float("contrast", "Edge contrast", Percent, 1.0, 100.0, 10.0),
                ParamSpec::float("frequency", "Frequency", NoUnit, 0.0, 100.0, 57.0),
                ALL_LAYERS,
                MODE,
                FEATHER,
                ANTI_ALIAS,
            ]
        },
        "select.colorRange" => const {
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
        },
        _ => &[],
    }
}
