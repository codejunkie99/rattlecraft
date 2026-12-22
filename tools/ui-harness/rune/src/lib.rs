//! TEST DOUBLE. This crate is **not** the Rune framework.
//!
//! It is a stand-in with the same public API as far as `rune-app/src` uses it. The code was
//! written from that use. The signatures of the motion functions and of the picture tiles come
//! from the real source. It has no window and no GPU code. It lays out the element tree, draws
//! it into an image with the CPU, sends events to the handlers and runs the UI tests.
//!
//! `tools/ui-harness/API.md` gives the origin of everything that is public here. The compiler
//! rejects all other calls.

#![forbid(unsafe_code)]

mod app;
mod cli;
pub mod clipboard;
mod color;
mod dump;
mod el;
mod event;
mod layout;
mod motion;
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

pub use app::{App, AppHandle, AppSpec, is_headless, set_app_id};
pub use color::Color;
pub use el::{El, PressHandler, canvas, col, el, icon, row, text};
pub use event::{
    ClipboardContent, ClipboardImage, Drag, FileDialogOptions, Key, KeyEvent, MagnifyEvent, Mods, Phase, PhysicalInput, PointerEvent, PointerKind,
    PointerMetrics, QuitResponse, TextEdit, Tx, WheelEvent,
};
pub use motion::{Anim, Curve, Easing, ElementShader, ShaderSpec, Transition};
pub use runtime::{Cx, Env, Runtime};
pub use shape::{Icon, Pixels, Shape};
pub use style::{ColorScheme, Cursor, ImageFilter, LineCap, PixelsWrap, ScrollSpec, SurfaceFit, TextStyle};

/// The clock of the framework. On the desktop it is the clock of the standard library.
pub mod time {
    pub use std::time::Instant;
}

#[doc(hidden)]
pub use el::kit_seam;
