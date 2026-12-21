//! TEST DOUBLE. This crate is **not** the Rune framework.
//!
//! It is a stand-in with the same public API as far as `rune-app/src` uses it. It was written
//! only from that use. It has no window and no GPU code. It lays out the element tree, draws
//! it into an image with the CPU, sends events to the handlers and runs the UI tests.
//!
//! Everything that is public here has a proof in `rune-app/src`: see
//! `tools/ui-harness/API.md`. The compiler rejects all other calls, so code that compiles with
//! the stand-in uses only the proven part of the framework.

#![forbid(unsafe_code)]

mod app;
mod cli;
mod color;
mod dump;
mod el;
mod event;
mod layout;
mod paint;
mod path;
mod raster;
mod report;
mod runtime;
mod script;
mod shape;
mod style;
mod svg;
mod text;

pub use app::{App, AppSpec, is_headless, set_app_id};
pub use color::Color;
pub use el::{El, PressHandler, canvas, col, el, icon, row, text};
pub use event::{Drag, FileDialogOptions, Key, KeyEvent, Mods, Phase, PointerEvent, TextEdit, Tx, WheelEvent};
pub use runtime::{Cx, Env, Runtime};
pub use shape::{Icon, Pixels, Shape};
pub use style::{ColorScheme, Cursor, ImageFilter, LineCap, ScrollSpec, SurfaceFit, TextStyle};

/// The clock of the framework. On the desktop it is the clock of the standard library.
pub mod time {
    pub use std::time::Instant;
}

#[doc(hidden)]
pub use el::kit_seam;
