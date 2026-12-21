//! The color picker.

use std::rc::Rc;

use rattlecraft_engine::color::Rgba8;

use crate::app::AppState;
use crate::ui::Edit;

/// What gets the color.
#[derive(Clone)]
pub enum Target {
    Foreground,
    Background,
    /// The color of the active type layer.
    Type,
    /// The stroke color of the shape tools.
    ShapeStroke,
    /// Any other color. `set` gets each change: `Begin` before the first change, `End` after the last change.
    Custom { title: String, start: Rgba8, set: Rc<dyn Fn(&mut AppState, Rgba8, Edit)> },
}

/// Opens the picker. If another dialog is open, it comes back when the picker closes.
pub fn open(st: &mut AppState, target: Target) {
    let _ = target;
    st.info("This window is not finished.");
}

/// The same for a color of a panel or a dialog.
pub fn pick(st: &mut AppState, title: &str, start: Rgba8, set: impl Fn(&mut AppState, Rgba8, Edit) + 'static) {
    open(st, Target::Custom { title: title.to_string(), start, set: Rc::new(set) });
}
