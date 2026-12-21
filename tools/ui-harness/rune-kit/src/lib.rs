//! TEST DOUBLE. This crate is **not** the widget crate of the Rune framework.
//!
//! It has only the two types that `rune-app/src` uses: [`Kit`] and [`TextInput`]. The sizes and
//! the colors come from the screenshots in `docs/screenshots`.

#![forbid(unsafe_code)]

use rune::{Color, El, TextEdit, TextStyle, el, kit_seam, row, text};

/// The colors of the widgets.
pub struct Kit {
    dark: bool,
}

impl Kit {
    /// The neutral color set, dark or light.
    pub fn neutral(dark: bool) -> Self {
        Self { dark }
    }
}

type Bind = Box<dyn FnOnce(El) -> El>;

/// A text input with one line.
pub struct TextInput {
    text: String,
    placeholder: String,
    bind: Option<Bind>,
}

impl TextInput {
    pub fn new(edit: &TextEdit) -> Self {
        Self { text: edit.text.clone(), placeholder: String::new(), bind: None }
    }

    /// The text that an empty input shows.
    pub fn placeholder(mut self, placeholder: &str) -> Self {
        self.placeholder = placeholder.to_string();
        self
    }

    /// Tells the input which text in the state it edits.
    pub fn on_edit<S: 'static>(mut self, edit: impl Fn(&mut S) -> &mut TextEdit + 'static) -> Self {
        self.bind = Some(Box::new(move |el| kit_seam::bind_edit(el, edit)));
        self
    }

    pub fn build(self, kit: &Kit) -> El {
        let grey = |v: f32, a: f32| Color { r: v, g: v, b: v, a };
        let (fill, ink, hint) = if kit.dark {
            (Color { r: 0.0116, g: 0.0123, b: 0.0144, a: 1.0 }, grey(0.9, 1.0), grey(0.25, 1.0))
        } else {
            (grey(1.0, 1.0), grey(0.01, 1.0), grey(0.35, 1.0))
        };
        let (content, color) = if self.text.is_empty() { (self.placeholder, hint) } else { (self.text, ink) };
        let input = row()
            .w(280.0)
            .h(28.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .fill(fill)
            .hit()
            // The natural line height of Inter puts the text at the pixel row of the reference.
            .child(el().h(13.0 * 1.21).child(text(content).font(TextStyle::new(13.0, 400.0)).color(color)));
        match self.bind {
            Some(bind) => bind(input),
            None => input,
        }
    }
}
