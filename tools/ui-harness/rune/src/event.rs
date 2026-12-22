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
    Text(String),
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Escape,
    Tab,
    Command(char),
    Function(u8),
}

/// The data of a pen or a finger. A mouse has none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct PointerMetrics {
    /// 0 to 1.
    pub pressure: Option<f32>,
    /// Degrees to the right and to the person.
    pub tilt_x: f32,
    pub tilt_y: f32,
    /// Rotation in degrees.
    pub twist: f32,
    /// The wheel of the barrel, -1 to 1.
    pub tangential_pressure: Option<f32>,
    pub eraser: bool,
}

/// The device that makes a pointer event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PointerKind {
    #[default]
    Mouse,
    Touch,
    Pen,
}

/// A key of the keyboard before the window gives it a meaning. The harness has only the modifier keys.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PhysicalInput {
    /// The modifier keys that are down now.
    Modifiers(Mods),
}

/// The modifier keys of a [`KeyEvent`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
    pub ctrl: bool,
    pub logo: bool,
}

impl Mods {
    pub const NONE: Self = Self { shift: false, alt: false, cmd: false, ctrl: false, logo: false };
    pub const SHIFT: Self = Self { shift: true, ..Self::NONE };
    pub const ALT: Self = Self { alt: true, ..Self::NONE };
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
    /// Distance from the press, in points of the window.
    pub dx: f32,
    pub dy: f32,
    pub phase: Phase,
    /// 2 for a double press, 3 for a triple press.
    pub clicks: u32,
    pub(crate) cancelled: bool,
    pub(crate) metrics: Option<PointerMetrics>,
    pub(crate) press_mods: Mods,
}

impl Drag {
    /// The data of the pen, if a pen makes this drag.
    pub fn metrics(&self) -> Option<PointerMetrics> {
        self.metrics
    }

    /// The modifier keys that were down at the start of the drag. [`Tx::mods`] has the keys that are down now.
    pub fn press_mods(&self) -> Mods {
        self.press_mods
    }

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

/// A turn of the wheel, or two fingers on a touchpad. `dx` and `dy` are the movement of the content: positive values
/// move it to the right and down. A turn of the wheel away from the user moves it down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct WheelEvent {
    pub dx: f32,
    pub dy: f32,
    /// Position of the pointer from the top left corner of the element.
    pub x: f32,
    pub y: f32,
    /// True for a touchpad, false for the steps of a wheel.
    pub precise: bool,
}

impl WheelEvent {
    pub fn new(dx: f32, dy: f32) -> Self {
        Self { dx, dy, ..Self::default() }
    }

    /// Sets the position in the window. The runtime changes it to the position in the element.
    pub fn at(self, x: f32, y: f32) -> Self {
        Self { x, y, ..self }
    }

    pub fn precise(self, precise: bool) -> Self {
        Self { precise, ..self }
    }
}

/// Two fingers that move apart or together on a touchpad, or a turn of the wheel with Ctrl. The new size is
/// `1.0 + delta` times the old size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct MagnifyEvent {
    pub delta: f32,
    /// Position of the pointer from the top left corner of the element.
    pub x: f32,
    pub y: f32,
}

impl MagnifyEvent {
    pub fn new(delta: f32) -> Self {
        Self { delta, ..Self::default() }
    }

    /// Sets the position in the window. The runtime changes it to the position in the element.
    pub fn at(self, x: f32, y: f32) -> Self {
        Self { x, y, ..self }
    }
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
    pub(crate) clipboard_write: Option<ClipboardContent>,
    pub(crate) clipboard_reads: Vec<ClipboardCallback>,
    pub(crate) mods: Mods,
    pub(crate) quit: bool,
}

type ClipboardCallback = Box<dyn FnOnce(&mut dyn Any, &ClipboardContent, &mut Tx)>;

/// A PNG file in the clipboard of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardImage {
    png: std::sync::Arc<[u8]>,
}

impl ClipboardImage {
    /// `None` when the bytes do not start with the header of a PNG file.
    pub fn from_png(png: impl Into<std::sync::Arc<[u8]>>) -> Option<Self> {
        let png = png.into();
        png.starts_with(b"\x89PNG\r\n\x1a\n").then_some(Self { png })
    }

    pub fn png(&self) -> &[u8] {
        &self.png
    }
}

/// The contents of the clipboard of the system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardContent {
    image: Option<ClipboardImage>,
}

impl ClipboardContent {
    pub fn with_image(mut self, image: ClipboardImage) -> Self {
        self.image = Some(image);
        self
    }

    pub fn image(&self) -> Option<&ClipboardImage> {
        self.image.as_ref()
    }
}

impl Tx {
    /// The modifier keys that are down while this handler runs.
    pub fn mods(&self) -> Mods {
        self.mods
    }

    /// Shows this change without motion. No effect here.
    pub fn instant(&mut self) {}

    /// Shows this change with motion, also when no input caused it. No effect here.
    pub fn animated(&mut self) {}

    /// Asks the application to end. The harness only keeps the request.
    pub fn request_quit(&mut self) {
        self.quit = true;
    }

    /// Asks for a call of `poll` after this time. The harness has no clock, so it only keeps the request.
    pub fn wake_after(&mut self, duration: std::time::Duration) {
        self.wakes.push(duration);
    }

    /// Writes to the clipboard of the system. The harness keeps the contents in the runtime.
    pub fn copy_rich(&mut self, content: ClipboardContent) {
        self.clipboard_write = Some(content);
    }

    /// Reads the clipboard of the system. `f` runs after the handler returns.
    pub fn read_clipboard<S: 'static>(&mut self, f: impl FnOnce(&mut S, &ClipboardContent, &mut Tx) + 'static) {
        self.clipboard_reads.push(Box::new(move |state, content, tx| f(downcast(state), content, tx)));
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

/// The answer to a request to end the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitResponse {
    Quit,
    /// The application stays open, for example because it shows a question.
    Defer,
}

/// Handlers are stored without the state type, because `El` has no type parameter.
pub(crate) fn downcast<S: 'static>(state: &mut dyn Any) -> &mut S {
    state
        .downcast_mut::<S>()
        .unwrap_or_else(|| panic!("a handler expects the state type {}, but the runtime has a different state", std::any::type_name::<S>()))
}
