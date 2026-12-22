//! Small style types of the public API.

/// Font size, weight and family of a text or of the text in a subtree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub(crate) size: f32,
    pub(crate) weight: f32,
    pub(crate) mono: bool,
}

impl TextStyle {
    pub const fn new(size: f32, weight: f32) -> Self {
        Self { size, weight, mono: false }
    }

    /// The same style with the monospace family.
    pub const fn mono(self) -> Self {
        Self { mono: true, ..self }
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self::new(14.0, 400.0)
    }
}

/// The shape of the pointer over an element. The harness only records it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cursor {
    #[default]
    Default,
    Pointer,
    Grab,
    Crosshair,
    Text,
    ZoomIn,
}

/// The color scheme that the window asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColorScheme {
    Dark,
}

/// How an image fills its element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SurfaceFit {
    /// The image keeps its proportions and covers the element. The rest is cut.
    Fill,
    /// The image takes the complete size of the element. The proportions can change.
    Stretch,
}

/// The place of an image in its element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ImagePlace {
    /// The image takes the complete size of the element. The proportions can change.
    Stretch,
    Cover,
    /// Copies with this size in points, from the top left corner.
    Repeat([f32; 2]),
    /// A place in points from the top left corner of the element. It can go over the edges.
    Wrap([f32; 4], PixelsWrap),
}

/// What an element shows outside of an image with a fixed place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PixelsWrap {
    /// Copies of the image.
    Repeat,
    /// The outermost pixels of the image.
    Extend,
}

/// How an image is sampled when its size on the screen is not its size in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageFilter {
    Nearest,
    #[default]
    Linear,
}

/// The end of a line in a [`Shape`](crate::Shape).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LineCap {
    Butt,
    Round,
}

/// The options of a scroll area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollSpec {
    /// The area shows the end of its content until the user scrolls.
    pub stick_bottom: bool,
}
