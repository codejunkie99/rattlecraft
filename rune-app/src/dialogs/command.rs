//! The window of a command that has parameters. The parameters come from the engine.

use crate::app::AppState;

/// Opens the window of a command. The result is false if the command has no parameters.
pub fn open(st: &mut AppState, id: &str) -> bool {
    let _ = (st, id);
    false
}
