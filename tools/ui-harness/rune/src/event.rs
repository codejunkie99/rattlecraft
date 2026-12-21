//! Input events and the transaction that a handler gets.

use std::any::Any;
use std::path::PathBuf;

/// A key of a [`KeyEvent`].
///
/// `Command` is a character with the platform command key. The real enum can have more
/// variants, so a `match` must have a wildcard arm. `non_exhaustive` makes sure of that.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Key {
    Escape,
    Enter,
    Backspace,
    Text(String),
    Command(char),
}

/// The modifier keys of a [`KeyEvent`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
    pub ctrl: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Mods,
}

/// The three phases of a [`Drag`]. `rune-app/src` matches them without a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// One event of a drag.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Drag {
    /// Position of the pointer from the top left corner of the element.
    pub x: f32,
    pub y: f32,
    /// Distance from the previous event of this drag.
    pub dx: f32,
    pub dy: f32,
    pub phase: Phase,
    pub(crate) cancelled: bool,
}

impl Drag {
    /// True for a `Phase::Up` that the system sent because the drag stopped without a release.
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }
}

/// A move of the pointer over an element.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PointerEvent {
    /// Position of the pointer from the top left corner of the element.
    pub x: f32,
    pub y: f32,
}

/// A turn of the wheel. A negative `dy` is a turn away from the user.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct WheelEvent {
    pub dy: f32,
}

/// The text of an input and its caret.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextEdit {
    pub text: String,
}

impl TextEdit {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// The options of a file dialog. The harness shows no dialog. It has the fields that the application uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDialogOptions {
    pub title: String,
    pub directory: Option<PathBuf>,
    pub file_name: Option<String>,
    pub filters: Vec<(String, Vec<String>)>,
    pub confirm_label: Option<String>,
}

impl FileDialogOptions {
    /// Adds a file type with its extensions.
    pub fn filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push((name.into(), extensions.iter().map(|e| (*e).into()).collect()));
        self
    }
}

/// The result of a file dialog: a path, `None` after Cancel, or an error of the system.
pub(crate) type FileDialogResult = Result<Option<PathBuf>, String>;
type FileCallback = Box<dyn FnOnce(&mut dyn Any, FileDialogResult, &mut Tx)>;

/// The requests of a handler to the framework.
#[derive(Default)]
pub struct Tx {
    pub(crate) file_requests: Vec<FileCallback>,
    pub(crate) wakes: Vec<std::time::Duration>,
}

impl Tx {
    /// Asks for a call of `poll` after this time. The harness has no clock, so it only keeps the request.
    pub fn wake_after(&mut self, duration: std::time::Duration) {
        self.wakes.push(duration);
    }

    /// Opens a file dialog. `done` gets the result after the handler returns.
    ///
    /// The harness has no dialog. It answers with the path that a script gives, or with
    /// `Ok(None)`, which is the same as Cancel.
    pub fn open_file<S: 'static>(
        &mut self,
        _options: FileDialogOptions,
        done: impl FnOnce(&mut S, Result<Option<PathBuf>, String>, &mut Tx) + 'static,
    ) {
        self.file_requests.push(Box::new(move |state, result, tx| {
            done(downcast(state), result, tx);
        }));
    }

    /// Asks for the name of a new file. The harness answers in the same way as for `open_file`.
    pub fn save_file<S: 'static>(
        &mut self,
        options: FileDialogOptions,
        done: impl FnOnce(&mut S, Result<Option<PathBuf>, String>, &mut Tx) + 'static,
    ) {
        self.open_file(options, done);
    }

    /// Asks for a folder. The harness answers in the same way as for `open_file`.
    pub fn open_folder<S: 'static>(
        &mut self,
        options: FileDialogOptions,
        done: impl FnOnce(&mut S, Result<Option<PathBuf>, String>, &mut Tx) + 'static,
    ) {
        self.open_file(options, done);
    }
}

/// Handlers are stored without the state type, because `El` has no type parameter.
pub(crate) fn downcast<S: 'static>(state: &mut dyn Any) -> &mut S {
    state.downcast_mut::<S>().unwrap_or_else(|| {
        panic!(
            "a handler expects the state type {}, but the runtime has a different state",
            std::any::type_name::<S>()
        )
    })
}
