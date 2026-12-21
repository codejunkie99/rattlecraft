//! The window that asks for a file path, and the functions that save a document.

use std::path::PathBuf;

use crate::app::AppState;

/// Asks for a path as text. Systems without a file dialog use it.
pub fn ask(st: &mut AppState, done: Box<dyn FnOnce(&mut AppState, PathBuf)>) {
    let _ = done;
    st.info("This window is not finished.");
}

/// Saves the document. A document without a file asks for a name.
pub fn save(st: &mut AppState) {
    save_as(st);
}

pub fn save_as(st: &mut AppState) {
    st.info("This window is not finished.");
}
