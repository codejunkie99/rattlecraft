//! The application description, and `App::run`, which is the command line tool of the harness.

use crate::el::El;
use crate::event::{QuitResponse, Tx};
use crate::runtime::{Cx, KeyFn};
use crate::style::ColorScheme;

/// The description of an application. `rune-app/src/main.rs` sets the first three fields and
/// takes the others from [`AppSpec::new`].
pub struct AppSpec<S: 'static> {
    pub min_size: Option<(f32, f32)>,
    /// Gets a key that no text input used. The result `true` means that the key had an effect.
    pub on_key: Option<fn(&mut S, &crate::KeyEvent, &mut Tx) -> bool>,
    /// Runs at the start of a frame with the seconds since the start. The result `true` means that the state changed.
    pub poll: Option<fn(&mut S, f64, &mut Tx) -> bool>,
    /// Names and functions that change the state to show one part of the user interface.
    pub scenes: &'static [(&'static str, fn(&mut S))],
    /// A struct update needs access to all fields. The names of these fields are not proven.
    #[doc(hidden)]
    pub __title: &'static str,
    #[doc(hidden)]
    pub __size: (f32, f32),
    #[doc(hidden)]
    pub __init: fn() -> S,
    #[doc(hidden)]
    pub __view: fn(&S, &mut Cx<S>) -> El,
}

impl<S: 'static> AppSpec<S> {
    pub fn new(title: &'static str, size: (f32, f32), init: fn() -> S, view: fn(&S, &mut Cx<S>) -> El) -> Self {
        Self { min_size: None, on_key: None, poll: None, scenes: &[], __title: title, __size: size, __init: init, __view: view }
    }

    pub(crate) fn key_fn(&self) -> Option<KeyFn<S>> {
        self.on_key
    }
}

/// An application. In the harness it has no window.
pub struct App<S: 'static> {
    pub(crate) spec: AppSpec<S>,
    pub(crate) scheme: Option<ColorScheme>,
}

impl<S: 'static> App<S> {
    pub fn new(spec: AppSpec<S>) -> Self {
        Self { spec, scheme: None }
    }

    pub fn color_scheme(mut self, scheme: ColorScheme) -> Self {
        self.scheme = Some(scheme);
        self
    }

    /// The question before the application ends. The harness never ends by itself, so it does not call the function.
    pub fn on_quit_request(self, _f: fn(&mut S, &mut Tx) -> QuitResponse) -> Self {
        self
    }

    /// The files that the system gives to the program. The harness has no system, so it does not call the function.
    pub fn on_open_files(self, _f: fn(&mut S, &[std::path::PathBuf], &mut Tx)) -> Self {
        self
    }

    /// The handle for another thread. The harness has no loop for events, so its handle does nothing.
    pub fn handle(&self) -> AppHandle<S> {
        AppHandle { state: std::marker::PhantomData }
    }

    /// Reads the command line and runs one command of the harness.
    pub fn run(self) {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        std::process::exit(crate::cli::main(&self, &arguments));
    }
}

/// Runs work on the thread of the window and wakes the window.
pub struct AppHandle<S: 'static> {
    state: std::marker::PhantomData<fn(S)>,
}

impl<S: 'static> AppHandle<S> {
    pub fn update(&self, _work: impl FnOnce(&mut S, &mut crate::event::Tx) + Send + 'static) {}
}

/// True if the application runs without a window. This is always the case in the harness.
pub fn is_headless() -> bool {
    true
}

/// Sets the identifier that the window system shows. The harness has no window system.
pub fn set_app_id(_id: &str) {}
