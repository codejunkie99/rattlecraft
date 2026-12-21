//! The command list of this area and the parameters of each command.

use super::actions::{SPEEDS, TEST_NAMES};
use super::model::{COLORS, MAX_LOOP};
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
    cmd("actions.setColors", "Set Foreground and Background Color…", "Edit", "Set the two colors. An action can record this step"),
];

const ACTION: ParamSpec = ParamSpec::text("action", "Action", "");
const SET: ParamSpec = ParamSpec::text("set", "Set", "");
const NAME: ParamSpec = ParamSpec::text("name", "Name", "");
const STEP: ParamSpec = ParamSpec::text("step", "Step", "0");
const AT: ParamSpec = ParamSpec::text("at", "Position", "");

const PLAY: &[ParamSpec] = &[
    ACTION,
    SET,
    ParamSpec::text("from", "Start at step", "0"),
    ParamSpec::choice("onError", "After an error", ON_ERROR, 0),
    ParamSpec::choice("undoSteps", "Undo steps", &["one", "each"], 0),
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
        "actions.new" => {
            const { &[NAME, SET, ParamSpec::text("functionKey", "Function key", ""), ParamSpec::choice("color", "Color", COLORS, 0)] }
        }
        "actions.newSet" => const { &[NAME] },
        "actions.delete" | "actions.duplicate" => const { &[ACTION, SET] },
        "actions.deleteSet" => const { &[SET] },
        "actions.rename" => const { &[NAME, ACTION, SET] },
        "actions.renameSet" => const { &[NAME, SET] },
        "actions.move" => {
            const { &[ACTION, SET, ParamSpec::text("toSet", "New set", ""), ParamSpec::int("position", "Position in the set (from 0)", Unit::None, 0, 9999, 0)] }
        }
        "actions.select" => const { &[ACTION, SET, STEP] },
        "actions.setOptions" => {
            const { &[NAME, ParamSpec::text("functionKey", "Function key", ""), ParamSpec::choice("color", "Color", COLORS, 0), ACTION, SET] }
        }
        "actions.addStep" => {
            const { &[ParamSpec::text("command", "Command", "image.autoTone"), AT, ParamSpec::bool("dialog", "Show dialog", false), ParamSpec::bool("enabled", "On", true)] }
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
            const { &[STEP, ParamSpec::text("command", "Command", ""), ParamSpec::bool("enabled", "On", true), ParamSpec::bool("dialog", "Show dialog", false)] }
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
        "actions.setColors" => const { &[ParamSpec::color("foreground", "Foreground", [0, 0, 0]), ParamSpec::color("background", "Background", [255, 255, 255])] },
        _ => &[],
    }
}
