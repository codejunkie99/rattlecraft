//! The command list of this area and the parameters of each command.

use super::actions::{SPEEDS, TEST_NAMES};
use super::model::{COLORS, MAX_LOOP};
use super::output::{CONFLICTS, FIT_MODES, FORMATS};
use super::player::{DEFAULT_MAX_DEPTH, DEFAULT_MAX_STEPS, MAX_MAX_DEPTH, MAX_MAX_STEPS, ON_ERROR};
use crate::session::CommandSpec;
use crate::studio5::params::{ParamSpec, Unit};

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const OVERRIDES: &[&str] = &[
    "actions.play",
    "actions.new",
    "actions.delete",
    "actions.duplicate",
    "actions.addStep",
    "actions.exportJson",
    "actions.importJson",
    "file.scripts.deleteAllEmptyLayers",
    "file.scripts.flattenAllMasks",
    "image.variables.define",
    "image.variables.addDataSet",
    "image.variables.applyDataSet",
    "image.variables.exportAll",
];

pub const COMMANDS: &[CommandSpec] = &[
    // Actions: play
    cmd("actions.resume", "Continue Action", "Window", "Continue an action that waits at a message, a dialog or a step"),
    cmd("actions.stopPlayback", "Cancel Action", "Window", "End an action that waits. The document keeps the result of the steps that ran"),
    cmd("actions.stepForward", "Play Next Step", "Window", "Run one step of the active action"),
    cmd("actions.setPlayback", "Playback Options…", "Window", "Set the speed: accelerated, step by step, or with a pause after each step"),
    // Actions: record
    cmd("actions.record", "Begin Recording", "Window", "Add each command to the active action or to a new action"),
    cmd("actions.stopRecording", "Stop Recording", "Window", "End the recording"),
    // Actions: sets and actions
    cmd("actions.newSet", "New Action Set…", "Window", "Make an empty set for actions"),
    cmd("actions.deleteSet", "Delete Action Set", "Window", "Delete a set and all its actions"),
    cmd("actions.rename", "Rename Action…", "Window", "Change the name of an action"),
    cmd("actions.renameSet", "Rename Action Set…", "Window", "Change the name of a set"),
    cmd("actions.move", "Move Action…", "Window", "Change the position of an action or move it to another set"),
    cmd("actions.select", "Select Action", "Window", "Make an action and a step active"),
    cmd("actions.setOptions", "Action Options…", "Window", "Set the name, the function key and the button color of an action"),
    cmd("actions.undoEdit", "Undo Change in Actions", "Window", "Return to the action list before the last change"),
    // Actions: steps
    cmd("actions.insertMenuItem", "Insert Menu Item…", "Window", "Add a menu command that opens its dialog when the action runs"),
    cmd("actions.insertStop", "Insert Stop…", "Window", "Add a message. The action waits until the user continues"),
    cmd("actions.insertPath", "Insert Path", "Window", "Add the active path to the action"),
    cmd("actions.insertCondition", "Insert Condition…", "Window", "Add a step that runs one of two lists or actions"),
    cmd("actions.insertLoop", "Insert Loop…", "Window", "Add a step that repeats a list or an action"),
    cmd("actions.editStep", "Edit Step…", "Window", "Change the command or the parameters of a step"),
    cmd("actions.deleteStep", "Delete Step", "Window", "Remove a step from an action"),
    cmd("actions.duplicateStep", "Duplicate Step", "Window", "Copy a step below itself"),
    cmd("actions.moveStep", "Move Step", "Window", "Change the position of a step, also into a condition or a loop"),
    cmd("actions.toggleStep", "Turn Step On or Off", "Window", "Include a step in the playback or skip it"),
    cmd("actions.toggleDialog", "Turn Dialog of Step On or Off", "Window", "Let the user change the parameters when the step runs"),
    // Actions: files and information
    cmd("actions.loadBuiltIn", "Load Built-in Actions…", "Window", "Add the built-in sets to the action list"),
    cmd("actions.load", "Load Actions…", "Window", "Add actions from a JSON file or a Photoshop ATN file"),
    cmd("actions.save", "Save Actions…", "Window", "Write actions to a JSON file or a set to a Photoshop ATN file"),
    cmd("actions.list", "List Actions", "Window", "Return all sets, actions and steps, with colors and function keys for the button mode"),
    cmd("actions.evaluate", "Test Expression…", "Window", "Return the value of an expression for the current document"),
    // Scripts for one document
    cmd("file.scripts.fitImage", "Fit Image…", "File", "Change the size so that the image fits into a box or fills it"),
    cmd(
        "file.scripts.conditionalModeChange",
        "Conditional Mode Change…",
        "File",
        "Change the color mode and the bit depth when the document has another one",
    ),
    cmd("file.scripts.renameLayers", "Rename Layers…", "File", "Give many layers names from a pattern with numbers"),
    cmd("file.scripts.selectLayers", "Select Layers by Filter…", "Select", "Select layers by name, kind, blend mode, color, effects, mask or lock"),
    cmd("file.scripts.flattenAllLayerEffects", "Flatten All Layer Effects", "File", "Draw the effects of each layer into its pixels"),
    cmd("file.scripts.exportLayers", "Export Layers to Files…", "File", "Write each layer to its own file"),
    cmd("file.scripts.splitTiles", "Split Image into Tiles…", "File", "Write the image as a grid of files"),
    cmd("file.automate.exportCopy", "Export a Copy…", "File", "Write a copy with a size, a format and a name pattern. The document does not change"),
    cmd("file.automate.watermark", "Add Watermark…", "File", "Add a layer with a text or a picture, one time or as a pattern"),
    // Variables and data sets
    cmd("image.variables.remove", "Remove Variable…", "Image", "Remove a variable from its layers"),
    cmd("image.variables.importDataSets", "Import Data Sets…", "Image", "Read data sets from a CSV, TSV or JSON file"),
    cmd("image.variables.exportDataSets", "Save Data Sets as Table…", "Image", "Write the data sets to a CSV, TSV or JSON file"),
    cmd("image.variables.deleteDataSet", "Delete Data Set…", "Image", "Delete one data set or all of them"),
    cmd("image.variables.renameDataSet", "Rename Data Set…", "Image", "Change the name of a data set"),
    cmd("image.variables.setValue", "Set Value in Data Set…", "Image", "Change one value of a data set"),
    cmd("image.variables.nextDataSet", "Next Data Set", "Image", "Apply the data set after the active one"),
    cmd("image.variables.previousDataSet", "Previous Data Set", "Image", "Apply the data set before the active one"),
    cmd("image.variables.preview", "Preview Data Set…", "Image", "Show a data set as one undo step until the preview ends, or write it to a file"),
    cmd("image.variables.endPreview", "End Data Set Preview", "Image", "Return to the document before the preview"),
    cmd("image.variables.check", "Check Data Sets", "Image", "Find missing values, files and layers, with the row and the column"),
    cmd("image.variables.list", "List Variables and Data Sets", "Image", "Return the variables and the data sets"),
    // Many files
    cmd("file.scripts.contactSheet", "Contact Sheet…", "File", "Put many images with their names on pages"),
    cmd("file.scripts.picturePackage", "Picture Package…", "File", "Put one image several times on a page of 8 x 10 inches"),
    cmd("file.scripts.loadFilesIntoStack", "Load Files into Stack…", "File", "Open many files as the layers of one document"),
    cmd("file.scripts.statistics", "Statistics…", "File", "Combine images or layers: median, mean, maximum and other values"),
    cmd("file.automate.batch", "Batch…", "File", "Run an action on many files and write the results"),
    cmd("file.automate.imageProcessor", "Image Processor…", "File", "Write JPEG, PSD, TIFF and PNG files with different sizes from many files"),
    cmd("file.automate.createDroplet", "Create Droplet…", "File", "Store an action and the batch settings in one file for the command line"),
    cmd("file.automate.runDroplet", "Run Droplet…", "File", "Run a droplet file on many files"),
    // Layer comps
    cmd("layer.comps.new", "New Layer Comp…", "Layer", "Store the visibility, the position and the appearance of all layers"),
    cmd("layer.comps.update", "Update Layer Comp", "Layer", "Store the current state of the layers in a comp"),
    cmd("layer.comps.apply", "Apply Layer Comp…", "Layer", "Give the layers the state of a comp"),
    cmd("layer.comps.next", "Next Layer Comp", "Layer", "Apply the comp after the applied one"),
    cmd("layer.comps.previous", "Previous Layer Comp", "Layer", "Apply the comp before the applied one"),
    cmd("layer.comps.restoreLast", "Restore Last Document State", "Layer", "Return to the state before the first comp"),
    cmd("layer.comps.setOptions", "Layer Comp Options…", "Layer", "Change the name, the comment and the stored parts of a comp"),
    cmd("layer.comps.delete", "Delete Layer Comp", "Layer", "Delete a comp. The layers do not change"),
    cmd("layer.comps.duplicate", "Duplicate Layer Comp", "Layer", "Copy a comp"),
    cmd("layer.comps.move", "Move Layer Comp…", "Layer", "Change the position of a comp in the list"),
    cmd("layer.comps.setSmartObjectComp", "Set Smart Object Comp…", "Layer", "Store the number of a comp inside the active smart object"),
    cmd("layer.comps.export", "Layer Comps to Files…", "File", "Write one file for each comp"),
    cmd("layer.comps.list", "List Layer Comps", "Layer", "Return all comps and their missing layers"),
    cmd("actions.setColors", "Set Foreground and Background Color…", "Edit", "Set the two colors. An action can record this step"),
];

const ACTION: ParamSpec = ParamSpec::text("action", "Action", "");
const SET: ParamSpec = ParamSpec::text("set", "Set", "");
const NAME: ParamSpec = ParamSpec::text("name", "Name", "");
const STEP: ParamSpec = ParamSpec::text("step", "Step", "0");
const AT: ParamSpec = ParamSpec::text("at", "Position", "");

const ANY: &[&str] = &["any", "yes", "no"];
const DIR: ParamSpec = ParamSpec::file("dir", "Output folder", &[], true);
const QUALITY: ParamSpec = ParamSpec::int("quality", "Quality", Unit::Percent, 1, 100, 90);
const WIDTH: ParamSpec = ParamSpec::int("width", "Width (0 = open)", Unit::Pixels, 0, 16384, 0);
const HEIGHT: ParamSpec = ParamSpec::int("height", "Height (0 = open)", Unit::Pixels, 0, 16384, 0);
const MODE: ParamSpec = ParamSpec::choice("mode", "Mode", FIT_MODES, 0);
const MATTE: ParamSpec = ParamSpec::color("matte", "Color below transparent pixels", [255, 255, 255]);
const CONFLICT: ParamSpec = ParamSpec::choice("conflict", "When a file exists", CONFLICTS, 0);
const SCOPE: ParamSpec = ParamSpec::choice("scope", "Layers", super::scripts::LAYER_SCOPES, 0);

const LAYER: ParamSpec = ParamSpec::text("layer", "Layer (blank = active layer)", "");
const DATA_SET: ParamSpec = ParamSpec::int("index", "Data set (from 0)", Unit::None, 0, 99_999, 0);

const INPUT: ParamSpec = ParamSpec::file("input", "Input folder", &[], false);
const OUTPUT: ParamSpec = ParamSpec::file("output", "Output folder", &[], true);
const SUBFOLDERS: ParamSpec = ParamSpec::bool("subfolders", "Include subfolders", false);
const PATTERN_NAME: ParamSpec = ParamSpec::text("pattern", "Name pattern", "{name}");
const METADATA: ParamSpec = ParamSpec::bool("keepMetadata", "Keep EXIF and XMP data", true);
const PARALLEL: ParamSpec = ParamSpec::int("parallel", "Files at the same time (0 = automatic)", Unit::None, 0, 64, 0);
const MEMORY: ParamSpec = ParamSpec::int("memoryMb", "Memory limit (MB)", Unit::None, 64, 1_048_576, 2048);
const DRY: ParamSpec = ParamSpec::bool("dryRun", "Test only, write no file", false);
const BATCH: &[ParamSpec] = &[
    INPUT,
    SUBFOLDERS,
    ParamSpec::bool("keepFolders", "Make the same subfolders in the output", false),
    ParamSpec::text("include", "File names (blank = all images)", ""),
    ACTION,
    SET,
    OUTPUT,
    PATTERN_NAME,
    ParamSpec::int("start", "First number", Unit::None, 0, 1_000_000, 1),
    ParamSpec::text("date", "Date for {date}", ""),
    ParamSpec::choice("format", "Format", FORMATS, 0),
    QUALITY,
    WIDTH,
    HEIGHT,
    MODE,
    ParamSpec::bool("enlarge", "Enlarge small images", false),
    MATTE,
    CONFLICT,
    ParamSpec::choice("onError", "After an error", &["continue", "stop"], 0),
    ParamSpec::file("log", "Log file", &["txt", "log"], true),
    METADATA,
    PARALLEL,
    MEMORY,
    ParamSpec::bool("overwriteSources", "Allow replacement of the input files", false),
    DRY,
];
const COMP: ParamSpec = ParamSpec::text("comp", "Comp name (blank = by position)", "");
const COMP_INDEX: ParamSpec = ParamSpec::int("index", "Comp position (from 0)", Unit::None, 0, 999, 0);
const COMMENT: ParamSpec = ParamSpec::text("comment", "Comment", "");
const VISIBILITY: ParamSpec = ParamSpec::bool("visibility", "Visibility", true);
const POSITION: ParamSpec = ParamSpec::bool("position", "Position", true);
const APPEARANCE: ParamSpec = ParamSpec::bool("appearance", "Appearance (layer style)", true);
const SMART: ParamSpec = ParamSpec::bool("smartObjects", "Comps of smart objects", false);

const PLAY: &[ParamSpec] = &[
    ACTION,
    SET,
    ParamSpec::text("from", "Start at step", "0"),
    ParamSpec::choice("onError", "After an error", ON_ERROR, 0),
    ParamSpec::choice("undoSteps", "Undo steps", &["one", "each"], 0),
    ParamSpec::bool("replaceChanged", "Steps can replace a document with unsaved changes", false),
    ParamSpec::choice("stops", "Messages and dialogs", &["pause", "skip"], 0),
    ParamSpec::choice("speed", "Speed", SPEEDS, 0),
    ParamSpec::float("pauseSeconds", "Pause (seconds)", Unit::None, 0.1, 60.0, 1.0),
    ParamSpec::int("maxSteps", "Step limit", Unit::None, 1, MAX_MAX_STEPS as i32, DEFAULT_MAX_STEPS as i32),
    ParamSpec::int("maxDepth", "Depth limit", Unit::None, 1, MAX_MAX_DEPTH as i32, DEFAULT_MAX_DEPTH as i32),
];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "actions.play" => PLAY,
        "actions.resume" => const { &[ParamSpec::bool("skip", "Skip the step that waits", false)] },
        "actions.stepForward" => const { &[ACTION, SET] },
        "actions.setPlayback" => {
            const { &[ParamSpec::choice("speed", "Speed", SPEEDS, 0), ParamSpec::float("pauseSeconds", "Pause (seconds)", Unit::None, 0.1, 60.0, 1.0)] }
        }
        "actions.record" => const { &[NAME, SET, AT] },
        "actions.new" => const { &[NAME, SET, ParamSpec::text("functionKey", "Function key", ""), ParamSpec::choice("color", "Color", COLORS, 0)] },
        "actions.newSet" => const { &[NAME] },
        "actions.delete" | "actions.duplicate" => const { &[ACTION, SET] },
        "actions.deleteSet" => const { &[SET] },
        "actions.rename" => const { &[NAME, ACTION, SET] },
        "actions.renameSet" => const { &[NAME, SET] },
        "actions.move" => {
            const {
                &[
                    ACTION,
                    SET,
                    ParamSpec::text("toSet", "New set", ""),
                    ParamSpec::int("position", "Position in the set (from 0)", Unit::None, 0, 9999, 0),
                ]
            }
        }
        "actions.select" => const { &[ACTION, SET, STEP] },
        "actions.setOptions" => {
            const { &[NAME, ParamSpec::text("functionKey", "Function key", ""), ParamSpec::choice("color", "Color", COLORS, 0), ACTION, SET] }
        }
        "actions.addStep" => {
            const {
                &[
                    ParamSpec::text("command", "Command", "image.autoTone"),
                    AT,
                    ParamSpec::bool("dialog", "Show dialog", false),
                    ParamSpec::bool("enabled", "On", true),
                ]
            }
        }
        "actions.insertMenuItem" => const { &[ParamSpec::text("command", "Command", ""), AT] },
        "actions.insertStop" => {
            const { &[ParamSpec::text("message", "Message", "Continue when you are ready."), ParamSpec::bool("allowContinue", "Allow Continue", true), AT] }
        }
        "actions.insertPath" => const { &[AT] },
        "actions.insertCondition" => {
            const {
                &[
                    ParamSpec::choice("test", "If", TEST_NAMES, 0),
                    ParamSpec::text("value", "Value", ""),
                    ParamSpec::text("condition", "Expression", ""),
                    ParamSpec::text("thenAction", "Then play", ""),
                    ParamSpec::text("elseAction", "Else play", ""),
                    ParamSpec::int("wrap", "Steps to move into the condition", Unit::None, 0, 1000, 0),
                    AT,
                ]
            }
        }
        "actions.insertLoop" => {
            const {
                &[
                    ParamSpec::text("count", "Number of passes", "2"),
                    ParamSpec::text("while", "While", ""),
                    ParamSpec::int("max", "Limit", Unit::None, 1, MAX_LOOP as i32, 1000),
                    ParamSpec::text("loopAction", "Play", ""),
                    ParamSpec::int("wrap", "Steps to move into the loop", Unit::None, 0, 1000, 0),
                    AT,
                ]
            }
        }
        "actions.editStep" => {
            const {
                &[
                    STEP,
                    ParamSpec::text("command", "Command", ""),
                    ParamSpec::bool("enabled", "On", true),
                    ParamSpec::bool("dialog", "Show dialog", false),
                ]
            }
        }
        "actions.deleteStep" | "actions.duplicateStep" | "actions.toggleStep" | "actions.toggleDialog" => const { &[STEP] },
        "actions.moveStep" => const { &[STEP, ParamSpec::text("to", "New position", ""), ParamSpec::bool("up", "Up", true)] },
        "actions.loadBuiltIn" => {
            const {
                &[ParamSpec::choice(
                    "set",
                    "Set",
                    &["all", "Web and Social Media", "Black and White", "Photo Effects", "Retouching", "Frames and Marks", "Production"],
                    0,
                )]
            }
        }
        "actions.load" => {
            const { &[ParamSpec::file("path", "File", &["json", "atn"], false), ParamSpec::bool("replace", "Replace the current actions", false)] }
        }
        "actions.save" => {
            const { &[ParamSpec::file("path", "File", &["json", "atn"], true), ParamSpec::choice("format", "Format", &["json", "atn"], 0), SET] }
        }
        "actions.exportJson" => const { &[ParamSpec::file("path", "File", &["json"], true)] },
        "actions.importJson" => const { &[ParamSpec::file("path", "File", &["json", "atn"], false)] },
        "actions.list" => const { &[ParamSpec::bool("steps", "With steps", false), ParamSpec::bool("builtIn", "With built-in actions", true)] },
        "actions.evaluate" => const { &[ParamSpec::text("expression", "Expression", "")] },
        "file.scripts.fitImage" => {
            const {
                &[
                    ParamSpec::int("width", "Width (0 = open)", Unit::Pixels, 0, 16384, 1920),
                    ParamSpec::int("height", "Height (0 = open)", Unit::Pixels, 0, 16384, 1920),
                    MODE,
                    ParamSpec::bool("enlarge", "Enlarge small images", false),
                ]
            }
        }
        "file.scripts.conditionalModeChange" => {
            const {
                &[
                    ParamSpec::text("from", "Source modes (blank = all)", ""),
                    ParamSpec::choice("to", "New mode", super::scripts::MODES, 0),
                    ParamSpec::int("depth", "Bits per channel (0 = no change)", Unit::None, 0, 32, 0),
                    ParamSpec::bool("flatten", "Flatten the layers", false),
                ]
            }
        }
        "file.scripts.renameLayers" => {
            const {
                &[
                    ParamSpec::text("pattern", "Pattern", "{name}"),
                    SCOPE,
                    ParamSpec::int("start", "First number", Unit::None, -1_000_000, 1_000_000, 1),
                    ParamSpec::int("step", "Step", Unit::None, -1000, 1000, 1),
                    ParamSpec::choice("order", "Count from", &["bottom", "top"], 0),
                    ParamSpec::text("find", "Find", ""),
                    ParamSpec::text("replace", "Replace with", ""),
                ]
            }
        }
        "file.scripts.selectLayers" => {
            const {
                &[
                    ParamSpec::text("name", "Name (* and ? are wildcards)", ""),
                    ParamSpec::choice("kind", "Kind", &["any", "pixel", "group", "adjustment", "fill", "type", "shape", "smartObject"], 0),
                    ParamSpec::text("blend", "Blend mode", ""),
                    ParamSpec::choice("color", "Color label", &["any", "none", "red", "orange", "yellow", "green", "blue", "violet", "gray"], 0),
                    ParamSpec::choice("effects", "Effects", ANY, 0),
                    ParamSpec::choice("mask", "Mask", ANY, 0),
                    ParamSpec::choice("locked", "Locked", ANY, 0),
                    ParamSpec::choice("visible", "Visible", ANY, 0),
                    ParamSpec::choice("clipped", "Clipped", ANY, 0),
                    ParamSpec::text("condition", "Expression", ""),
                    ParamSpec::choice("action", "Selection", &["replace", "add", "subtract", "intersect"], 0),
                ]
            }
        }
        "file.scripts.deleteAllEmptyLayers" => const { &[ParamSpec::bool("groups", "Also empty groups", true)] },
        "file.scripts.flattenAllLayerEffects" => const { &[ParamSpec::bool("rasterize", "Also type, shape and smart object layers", true)] },
        "file.scripts.exportLayers" => {
            const {
                &[
                    DIR,
                    ParamSpec::text("pattern", "Name pattern", "{prefix}{index:04}_{name}"),
                    ParamSpec::text("prefix", "Prefix", ""),
                    ParamSpec::choice("format", "Format", FORMATS, 1),
                    QUALITY,
                    SCOPE,
                    ParamSpec::choice("groups", "Groups", &["separate", "merged"], 0),
                    ParamSpec::bool("trim", "Remove transparent borders", false),
                    WIDTH,
                    HEIGHT,
                    MATTE,
                    CONFLICT,
                ]
            }
        }
        "file.scripts.splitTiles" => {
            const {
                &[
                    DIR,
                    ParamSpec::int("columns", "Columns", Unit::None, 1, 1000, 2),
                    ParamSpec::int("rows", "Rows", Unit::None, 1, 1000, 2),
                    ParamSpec::int("tileWidth", "Tile width (0 = from columns)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::int("tileHeight", "Tile height (0 = from rows)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::int("overlap", "Overlap", Unit::Pixels, 0, 4096, 0),
                    ParamSpec::text("pattern", "Name pattern", "{doc.name}_r{row:02}_c{column:02}"),
                    ParamSpec::choice("format", "Format", FORMATS, 1),
                    QUALITY,
                    MATTE,
                    CONFLICT,
                ]
            }
        }
        "file.automate.exportCopy" => {
            const {
                &[
                    DIR,
                    ParamSpec::text("pattern", "Name pattern", "{doc.name}"),
                    ParamSpec::choice("format", "Format", FORMATS, 0),
                    QUALITY,
                    WIDTH,
                    HEIGHT,
                    MODE,
                    ParamSpec::bool("enlarge", "Enlarge small images", false),
                    MATTE,
                    ParamSpec::text("date", "Date for {date}", ""),
                    CONFLICT,
                ]
            }
        }
        "file.automate.watermark" => {
            const {
                &[
                    ParamSpec::text("text", "Text", "© {doc.name}"),
                    ParamSpec::file("image", "Picture", &["png", "jpg", "webp", "psd"], false),
                    ParamSpec::choice("position", "Position", super::images::POSITIONS, 8),
                    ParamSpec::float("size", "Size (% of the longest side)", Unit::Percent, 0.1, 100.0, 4.0),
                    ParamSpec::float("opacity", "Opacity", Unit::Percent, 1.0, 100.0, 60.0),
                    ParamSpec::color("color", "Color", [255, 255, 255]),
                    ParamSpec::choice("font", "Font", super::watermark::FONTS, 2),
                    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
                    ParamSpec::float("margin", "Margin (% of the longest side)", Unit::Percent, -50.0, 50.0, 2.0),
                    ParamSpec::bool("shadow", "Shadow", true),
                    ParamSpec::bool("tile", "Repeat as a pattern", false),
                    ParamSpec::float("spacing", "Space between marks", Unit::Percent, 0.0, 1000.0, 60.0),
                ]
            }
        }
        "image.variables.define" => {
            const {
                &[
                    ParamSpec::text("name", "Name", "var1"),
                    ParamSpec::choice("kind", "Kind", super::variables::KINDS, 0),
                    LAYER,
                    ParamSpec::choice("method", "Picture size", super::variables::METHODS, 0),
                    ParamSpec::choice("align", "Alignment", super::images::POSITIONS, 4),
                    ParamSpec::bool("clip", "Cut to the box of the layer", false),
                ]
            }
        }
        "image.variables.remove" => const { &[NAME, LAYER, ParamSpec::bool("all", "All variables", false)] },
        "image.variables.addDataSet" => const { &[NAME] },
        "image.variables.applyDataSet" => const { &[DATA_SET, NAME] },
        "image.variables.deleteDataSet" => const { &[DATA_SET, NAME, ParamSpec::bool("all", "All data sets", false)] },
        "image.variables.renameDataSet" => const { &[ParamSpec::text("newName", "New name", ""), DATA_SET, NAME] },
        "image.variables.setValue" => const { &[ParamSpec::text("variable", "Variable", ""), ParamSpec::text("value", "Value", ""), DATA_SET, SET] },
        "image.variables.preview" => const { &[DATA_SET, NAME, ParamSpec::file("path", "File (blank = canvas)", &["png", "jpg"], true)] },
        "image.variables.importDataSets" => {
            const {
                &[
                    ParamSpec::file("path", "File", &["csv", "tsv", "txt", "json"], false),
                    ParamSpec::choice("encoding", "Encoding", super::csv::ENCODINGS, 0),
                    ParamSpec::choice("separator", "Separator", super::csv::SEPARATORS, 0),
                    ParamSpec::text("nameColumn", "Column with the names of the data sets", ""),
                    ParamSpec::bool("replace", "Replace the current data sets", true),
                ]
            }
        }
        "image.variables.exportDataSets" => const { &[ParamSpec::file("path", "File", &["csv", "tsv", "json"], true)] },
        "image.variables.exportAll" => {
            const {
                &[
                    DIR,
                    ParamSpec::text("pattern", "Name pattern", "{set}"),
                    ParamSpec::choice("format", "Format", FORMATS, 1),
                    QUALITY,
                    WIDTH,
                    HEIGHT,
                    MATTE,
                    ParamSpec::choice("conflict", "When a file exists", CONFLICTS, 1),
                    ParamSpec::bool("continueOnError", "Go on after an error", false),
                ]
            }
        }
        "file.scripts.contactSheet" => {
            const {
                &[
                    INPUT,
                    SUBFOLDERS,
                    ParamSpec::choice("paper", "Paper", super::sheets::PAPER_NAMES, 0),
                    ParamSpec::bool("landscape", "Landscape", false),
                    ParamSpec::int("ppi", "Resolution (pixels per inch)", Unit::None, 10, 1200, 150),
                    ParamSpec::int("columns", "Columns", Unit::None, 1, 100, 4),
                    ParamSpec::int("rows", "Rows", Unit::None, 1, 100, 5),
                    ParamSpec::bool("across", "Fill rows first", true),
                    ParamSpec::bool("rotate", "Turn images for the best fit", false),
                    ParamSpec::float("margin", "Margin (mm)", Unit::None, 0.0, 200.0, 10.0),
                    ParamSpec::float("gap", "Space between cells (mm)", Unit::None, 0.0, 100.0, 4.0),
                    ParamSpec::bool("captions", "File names as captions", true),
                    ParamSpec::bool("showExtension", "Show the extension", false),
                    ParamSpec::float("fontSize", "Font size (points)", Unit::None, 2.0, 72.0, 8.0),
                    ParamSpec::color("background", "Page color", [255, 255, 255]),
                    ParamSpec::color("textColor", "Text color", [40, 40, 40]),
                    ParamSpec::int("page", "Page to open", Unit::None, 1, 100_000, 1),
                    ParamSpec::file("outputDir", "Write all pages to this folder", &[], true),
                    ParamSpec::choice("format", "Format of the pages", FORMATS, 0),
                ]
            }
        }
        "file.scripts.picturePackage" => {
            const {
                &[
                    ParamSpec::choice("layout", "Layout (inches)", super::sheets::PACKAGE_NAMES, 1),
                    ParamSpec::int("ppi", "Resolution (pixels per inch)", Unit::None, 36, 1200, 300),
                    ParamSpec::choice("mode", "Picture size", &["fill", "fit"], 0),
                    ParamSpec::text("label", "Label", ""),
                    ParamSpec::file("path", "Image (blank = this document)", &["jpg", "png", "tiff", "psd"], false),
                    ParamSpec::color("background", "Page color", [255, 255, 255]),
                ]
            }
        }
        "file.scripts.loadFilesIntoStack" => {
            const {
                &[
                    INPUT,
                    SUBFOLDERS,
                    ParamSpec::bool("align", "Align the layers", false),
                    ParamSpec::bool("smartObject", "Make a smart object", false),
                ]
            }
        }
        "file.scripts.statistics" => const { &[ParamSpec::choice("statistic", "Statistic", super::sheets::STATISTICS, 1), INPUT, SUBFOLDERS] },
        "file.automate.batch" => BATCH,
        "file.automate.imageProcessor" => {
            const {
                &[
                    INPUT,
                    SUBFOLDERS,
                    OUTPUT,
                    PATTERN_NAME,
                    ParamSpec::bool("jpeg", "Save as JPEG", true),
                    QUALITY,
                    ParamSpec::int("jpegWidth", "JPEG width (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::int("jpegHeight", "JPEG height (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::bool("psd", "Save as PSD", false),
                    ParamSpec::int("psdWidth", "PSD width (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::int("psdHeight", "PSD height (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::bool("tiff", "Save as TIFF", false),
                    ParamSpec::int("tiffWidth", "TIFF width (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::int("tiffHeight", "TIFF height (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::bool("png", "Save as PNG", false),
                    ParamSpec::int("pngWidth", "PNG width (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ParamSpec::int("pngHeight", "PNG height (0 = open)", Unit::Pixels, 0, 16384, 0),
                    ACTION,
                    SET,
                    CONFLICT,
                    METADATA,
                    PARALLEL,
                    MEMORY,
                    DRY,
                ]
            }
        }
        "file.automate.createDroplet" => {
            const {
                &[
                    ParamSpec::file("path", "Droplet file", &["json"], true),
                    ACTION,
                    SET,
                    OUTPUT,
                    PATTERN_NAME,
                    ParamSpec::choice("format", "Format", FORMATS, 0),
                    QUALITY,
                    WIDTH,
                    HEIGHT,
                    CONFLICT,
                ]
            }
        }
        "file.automate.runDroplet" => const { &[ParamSpec::file("path", "Droplet file", &["json"], false), INPUT, OUTPUT] },
        "layer.comps.new" => const { &[NAME, COMMENT, VISIBILITY, POSITION, APPEARANCE, SMART] },
        "layer.comps.setOptions" => const { &[COMP, COMP_INDEX, NAME, COMMENT, VISIBILITY, POSITION, APPEARANCE, SMART] },
        "layer.comps.update" | "layer.comps.apply" | "layer.comps.delete" | "layer.comps.duplicate" => const { &[COMP, COMP_INDEX] },
        "layer.comps.move" => const { &[ParamSpec::int("to", "New position (from 0)", Unit::None, 0, 999, 0), COMP, COMP_INDEX] },
        "layer.comps.setSmartObjectComp" => {
            const { &[ParamSpec::int("smartComp", "Comp number in the smart object (0 = none)", Unit::None, 0, i32::MAX, 0), COMP, COMP_INDEX] }
        }
        "layer.comps.export" => {
            const {
                &[
                    DIR,
                    ParamSpec::text("pattern", "Name pattern", "{doc.name}_{index:04}_{name}"),
                    ParamSpec::choice("format", "Format", FORMATS, 1),
                    QUALITY,
                    COMP,
                    WIDTH,
                    HEIGHT,
                    MATTE,
                    CONFLICT,
                ]
            }
        }
        "actions.setColors" => {
            const { &[ParamSpec::color("foreground", "Foreground", [0, 0, 0]), ParamSpec::color("background", "Background", [255, 255, 255])] }
        }
        _ => &[],
    }
}
