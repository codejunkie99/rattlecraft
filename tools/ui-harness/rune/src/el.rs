//! The element builder.
//!
//! A view function returns a tree of [`El`] values. Each method takes the element and returns
//! it with one property changed. The type has no type parameter for the application state, so
//! the handlers are stored without it and check the type when they run.

use std::any::Any;
use std::path::PathBuf;
use std::rc::Rc;

use crate::color::Color;
use crate::event::{Drag, MagnifyEvent, PointerEvent, TextEdit, Tx, WheelEvent, downcast};
use crate::motion::{Anim, ElementShader, Transition};
use crate::shape::{Icon, Pixels, Shape};
use crate::style::{Cursor, ImageFilter, ImagePlace, PixelsWrap, ScrollSpec, SurfaceFit, TextStyle};

/// An element of the user interface.
#[must_use = "an element has an effect only as a child of another element or as the result of a view"]
pub struct El(pub(crate) Box<Node>);

pub(crate) type PressFn = Rc<dyn Fn(&mut dyn Any, &mut Tx)>;
pub(crate) type DragFn = Rc<dyn Fn(&mut dyn Any, &mut Drag, &mut Tx)>;
pub(crate) type WheelFn = Rc<dyn Fn(&mut dyn Any, WheelEvent, &mut Tx) -> bool>;
pub(crate) type MagnifyFn = Rc<dyn Fn(&mut dyn Any, MagnifyEvent, &mut Tx) -> bool>;
pub(crate) type MoveFn = Rc<dyn Fn(&mut dyn Any, PointerEvent, &mut Tx)>;
pub(crate) type DropFn = Rc<dyn Fn(&mut dyn Any, &[PathBuf], &mut Tx)>;
pub(crate) type DropHoverFn = Rc<dyn Fn(&mut dyn Any, bool, &mut Tx)>;
pub(crate) type EditFn = Rc<dyn for<'a> Fn(&'a mut dyn Any) -> &'a mut TextEdit>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Len {
    Auto,
    Px(f32),
    /// The size of the content box of the parent.
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dir {
    Row,
    Col,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    /// Text and images keep their size. A box without a size gets the size of the container.
    Stretch,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Justify {
    Start,
    Center,
    End,
    Between,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shadow {
    pub dy: f32,
    pub blur: f32,
    pub color: Color,
}

pub(crate) enum Kind {
    Box,
    Text(String),
    Icon(&'static Icon, f32),
    Canvas(Shape),
}

/// Sides are in the order top, right, bottom, left.
pub(crate) struct Style {
    pub dir: Dir,
    pub width: Len,
    pub height: Len,
    pub max_height: Option<f32>,
    pub grow: f32,
    pub gap: f32,
    pub padding: [f32; 4],
    pub margin: [f32; 4],
    pub align: Align,
    pub justify: Justify,
    pub flex_wrap: bool,
    pub text_wrap: bool,
    pub absolute: Option<[f32; 2]>,
    pub fill: Option<Color>,
    pub hover: Option<Color>,
    pub border: Option<([f32; 4], Color)>,
    pub radius: f32,
    pub shadow: Option<Shadow>,
    pub clip: Option<f32>,
    pub scroll: Option<ScrollSpec>,
    pub color: Option<Color>,
    pub font: Option<TextStyle>,
    pub image: Option<(Pixels, ImagePlace)>,
    /// The six numbers of `transform_matrix`, and the point that stays in place.
    pub matrix: Option<[f32; 6]>,
    pub origin: [f32; 2],
    pub image_filter: ImageFilter,
    pub shape: Option<Shape>,
    pub cursor: Option<Cursor>,
    pub hit: bool,
    pub inert: bool,
}

#[derive(Default)]
pub(crate) struct Handlers {
    pub press: Option<PressFn>,
    pub drag: Option<DragFn>,
    pub wheel: Option<WheelFn>,
    pub magnify: Option<MagnifyFn>,
    pub pointer_move: Option<MoveFn>,
    pub drop_files: Option<DropFn>,
    pub drop_hover: Option<DropHoverFn>,
    /// The text input widget of `rune-kit` sets this.
    pub edit: Option<EditFn>,
}

pub(crate) struct Node {
    pub kind: Kind,
    pub style: Style,
    pub handlers: Handlers,
    pub key: Option<String>,
    pub role: Option<String>,
    pub help: Option<String>,
    pub children: Vec<El>,
}

fn node(kind: Kind, dir: Dir) -> El {
    El(Box::new(Node {
        kind,
        style: Style {
            dir,
            width: Len::Auto,
            height: Len::Auto,
            max_height: None,
            grow: 0.0,
            gap: 0.0,
            padding: [0.0; 4],
            margin: [0.0; 4],
            align: Align::Stretch,
            justify: Justify::Start,
            flex_wrap: false,
            text_wrap: false,
            absolute: None,
            fill: None,
            hover: None,
            border: None,
            radius: 0.0,
            shadow: None,
            clip: None,
            scroll: None,
            color: None,
            font: None,
            image: None,
            matrix: None,
            origin: [0.5, 0.5],
            image_filter: ImageFilter::Linear,
            shape: None,
            cursor: None,
            hit: false,
            inert: false,
        },
        handlers: Handlers::default(),
        key: None,
        role: None,
        help: None,
        children: Vec::new(),
    }))
}

/// A plain box. As in Rune, it puts its children next to each other. Use [`col`] for a scroll area.
pub fn el() -> El {
    node(Kind::Box, Dir::Row)
}

/// A box that puts its children next to each other.
pub fn row() -> El {
    node(Kind::Box, Dir::Row)
}

/// A box that puts its children below each other.
pub fn col() -> El {
    node(Kind::Box, Dir::Col)
}

/// One line of text, or more lines with [`El::wrap`].
pub fn text(content: impl Into<String>) -> El {
    node(Kind::Text(content.into()), Dir::Row)
}

/// An icon in a square of `size`.
pub fn icon(icon: &'static Icon, size: f32) -> El {
    node(Kind::Icon(icon, size), Dir::Row)
}

/// An element that draws a shape and takes the size of its parent.
pub fn canvas(shape: Shape) -> El {
    let mut canvas = node(Kind::Canvas(shape), Dir::Row);
    canvas.0.style.width = Len::Full;
    canvas.0.style.height = Len::Full;
    canvas
}

/// A handler for [`El::on_press`]: a function of the state, or of the state and a [`Tx`].
///
/// `M` is only a mark that lets the compiler tell the two forms apart.
pub trait PressHandler<M>: 'static {
    #[doc(hidden)]
    fn erase(self) -> PressSlot;
}

/// The stored form of a press handler.
#[doc(hidden)]
pub struct PressSlot(pub(crate) PressFn);

impl<S: 'static, F: Fn(&mut S) + 'static> PressHandler<fn(&mut S)> for F {
    fn erase(self) -> PressSlot {
        PressSlot(Rc::new(move |state, _| self(downcast(state))))
    }
}

impl<S: 'static, F: Fn(&mut S, &mut Tx) + 'static> PressHandler<fn(&mut S, &mut Tx)> for F {
    fn erase(self) -> PressSlot {
        PressSlot(Rc::new(move |state, tx| self(downcast(state), tx)))
    }
}

impl El {
    /// The name of the element for tests, for the scroll position and for the hover state.
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.0.key = Some(key.into());
        self
    }

    /// The accessibility role, for example `"menu"`.
    pub fn role(mut self, role: impl Into<String>) -> Self {
        self.0.role = Some(role.into());
        self
    }

    /// The help text. It is the accessibility label of an element without text.
    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.0.help = Some(help.into());
        self
    }

    pub fn cursor(mut self, cursor: Cursor) -> Self {
        self.0.style.cursor = Some(cursor);
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.0.children.push(child);
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.0.style.width = Len::Px(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.0.style.height = Len::Px(height);
        self
    }

    pub fn size(self, width: f32, height: f32) -> Self {
        self.w(width).h(height)
    }

    pub fn w_full(mut self) -> Self {
        self.0.style.width = Len::Full;
        self
    }

    pub fn h_full(mut self) -> Self {
        self.0.style.height = Len::Full;
        self
    }

    pub fn max_h(mut self, height: f32) -> Self {
        self.0.style.max_height = Some(height);
        self
    }

    /// The part of the free space of the parent that the element gets.
    pub fn grow(mut self, factor: f32) -> Self {
        self.0.style.grow = factor;
        self
    }

    /// The space between two children.
    pub fn gap(mut self, gap: f32) -> Self {
        self.0.style.gap = gap;
        self
    }

    pub fn padding(mut self, all: f32) -> Self {
        self.0.style.padding = [all; 4];
        self
    }

    pub fn px(mut self, horizontal: f32) -> Self {
        self.0.style.padding[1] = horizontal;
        self.0.style.padding[3] = horizontal;
        self
    }

    pub fn py(mut self, vertical: f32) -> Self {
        self.0.style.padding[0] = vertical;
        self.0.style.padding[2] = vertical;
        self
    }

    pub fn pt(mut self, top: f32) -> Self {
        self.0.style.padding[0] = top;
        self
    }

    pub fn mt(mut self, top: f32) -> Self {
        self.0.style.margin[0] = top;
        self
    }

    pub fn mr(mut self, right: f32) -> Self {
        self.0.style.margin[1] = right;
        self
    }

    pub fn my(mut self, vertical: f32) -> Self {
        self.0.style.margin[0] = vertical;
        self.0.style.margin[2] = vertical;
        self
    }

    /// Puts the children in the center of both axes.
    pub fn center(mut self) -> Self {
        self.0.style.align = Align::Center;
        self.0.style.justify = Justify::Center;
        self
    }

    pub fn items_center(mut self) -> Self {
        self.0.style.align = Align::Center;
        self
    }

    pub fn items_end(mut self) -> Self {
        self.0.style.align = Align::End;
        self
    }

    pub fn justify_between(mut self) -> Self {
        self.0.style.justify = Justify::Between;
        self
    }

    pub fn justify_end(mut self) -> Self {
        self.0.style.justify = Justify::End;
        self
    }

    /// Starts a new line of children when the current line is full.
    pub fn flex_wrap(mut self) -> Self {
        self.0.style.flex_wrap = true;
        self
    }

    /// Breaks the text of this element into lines.
    pub fn wrap(mut self) -> Self {
        self.0.style.text_wrap = true;
        self
    }

    /// Takes the element out of the flow and puts it at a position in its parent.
    pub fn absolute(mut self, x: f32, y: f32) -> Self {
        self.0.style.absolute = Some([x, y]);
        self
    }

    pub fn fill(mut self, color: Color) -> Self {
        self.0.style.fill = Some(color);
        self
    }

    /// The fill while the pointer is over the element.
    pub fn hover(mut self, color: Color) -> Self {
        self.0.style.hover = Some(color);
        self
    }

    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.0.style.border = Some(([width; 4], color));
        self
    }

    /// Borders with the widths `[top, right, bottom, left]`.
    pub fn border_sides(mut self, widths: [f32; 4], color: Color) -> Self {
        self.0.style.border = Some((widths, color));
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.0.style.radius = radius;
        self
    }

    /// A shadow below the element with a vertical offset and a blur size.
    pub fn shadow(mut self, dy: f32, blur: f32, color: Color) -> Self {
        self.0.style.shadow = Some(Shadow { dy, blur, color });
        self
    }

    /// Hides the parts of the children outside the element. The corners have `radius`.
    pub fn clip_rounded(mut self, radius: f32) -> Self {
        self.0.style.clip = Some(radius);
        self
    }

    /// The color of the text and the icons in the subtree.
    pub fn color(mut self, color: Color) -> Self {
        self.0.style.color = Some(color);
        self
    }

    /// The style of the text in the subtree.
    pub fn font(mut self, font: TextStyle) -> Self {
        self.0.style.font = Some(font);
        self
    }

    /// Draws a shape in the element, below its children.
    pub fn shape(mut self, shape: Shape) -> Self {
        self.0.style.shape = Some(shape);
        self
    }

    /// Draws an image in the element, below its children.
    pub fn pixels_fit(mut self, pixels: &Pixels, fit: SurfaceFit) -> Self {
        // A strip with one row of colors shows only its middle color with `Fill`. This is always a mistake.
        let [w, h] = pixels.data().map_or([0, 0], |p| [p.width, p.height]);
        let strip = w.min(h) == 1 && w.max(h) >= 16;
        assert!(!strip || fit == SurfaceFit::Stretch, "a picture of {w} x {h} pixels needs SurfaceFit::Stretch");
        let place = match fit {
            SurfaceFit::Fill => ImagePlace::Cover,
            SurfaceFit::Stretch => ImagePlace::Stretch,
        };
        self.0.style.image = Some((pixels.clone(), place));
        self
    }

    /// Draws an image with the size of the element, below its children.
    pub fn pixels(mut self, pixels: &Pixels) -> Self {
        self.0.style.image = Some((pixels.clone(), ImagePlace::Stretch));
        self
    }

    /// Fills the element with copies of an image. `tile` is the size of a copy in points.
    pub fn pixels_tile(mut self, pixels: &Pixels, tile: [f32; 2]) -> Self {
        self.0.style.image = Some((pixels.clone(), ImagePlace::Repeat(tile)));
        self
    }

    /// Draws an image at `rect` (x, y, width and height in points from the top left corner). The element cuts it.
    pub fn pixels_wrap(mut self, pixels: &Pixels, rect: [f32; 4], wrap: PixelsWrap) -> Self {
        self.0.style.image = Some((pixels.clone(), ImagePlace::Wrap(rect, wrap)));
        self
    }

    /// Draws the element and its subtree through a matrix in the order of `matrix()` in CSS. The harness draws
    /// this only for an element that is opaque and that the pointer ignores.
    pub fn transform_matrix(mut self, matrix: [f32; 6]) -> Self {
        self.0.style.matrix = Some(matrix);
        self
    }

    /// The point of the element that a transform keeps in place. (0, 0) is the top left corner, (1, 1) the bottom right.
    pub fn origin(mut self, x: f32, y: f32) -> Self {
        self.0.style.origin = [x, y];
        self
    }

    /// Changes the pixels of the subtree on the GPU. No effect here.
    pub fn shader(self, _shader: ElementShader) -> Self {
        self
    }

    /// Changes in the subtree have no motion. No effect here.
    pub fn instant_changes(self) -> Self {
        self
    }

    pub fn image_filter(mut self, filter: ImageFilter) -> Self {
        self.0.style.image_filter = filter;
        self
    }

    /// The size of the element while the pointer holds it. No effect here.
    pub fn press_scale(self, _scale: f32) -> Self {
        self
    }

    /// How the hover color appears and disappears. No effect here: a frame shows the final color.
    pub fn hover_motion(self, _enter: impl Into<Anim>, _exit: impl Into<Anim>) -> Self {
        self
    }

    /// How the element appears and disappears. No effect here.
    pub fn transition(self, _transition: Transition) -> Self {
        self
    }

    pub fn transition_motion(self, _enter: impl Into<Anim>, _exit: impl Into<Anim>) -> Self {
        self
    }

    /// An open element has the height of its content, a closed element has no height. The frame shows the final state.
    pub fn animated_height_auto(mut self, open: bool, _anim: impl Into<Anim>) -> Self {
        if !open {
            self.0.style.height = Len::Px(0.0);
            self.0.style.clip = Some(0.0);
        }
        self
    }

    /// Makes the element a target for the pointer.
    pub fn hit(mut self) -> Self {
        self.0.style.hit = true;
        self
    }

    /// The pointer ignores the element and its subtree.
    pub fn inert(mut self) -> Self {
        self.0.style.inert = true;
        self
    }

    /// Makes the element a vertical scroll area. It hides the content outside its box.
    pub fn scroll(mut self, spec: ScrollSpec) -> Self {
        self.0.style.scroll = Some(spec);
        self
    }

    /// Runs `handler` after a press and a release on the element.
    pub fn on_press<M>(mut self, handler: impl PressHandler<M>) -> Self {
        self.0.handlers.press = Some(handler.erase().0);
        self
    }

    /// Runs `handler` for the start, for each move and for the end of a drag.
    pub fn on_drag<S: 'static>(mut self, handler: impl Fn(&mut S, &mut Drag, &mut Tx) + 'static) -> Self {
        self.0.handlers.drag = Some(Rc::new(move |state, drag, tx| handler(downcast(state), drag, tx)));
        self
    }

    /// Runs `handler` for a turn of the wheel. The result `true` stops the event.
    pub fn on_wheel<S: 'static>(mut self, handler: impl Fn(&mut S, WheelEvent, &mut Tx) -> bool + 'static) -> Self {
        self.0.handlers.wheel = Some(Rc::new(move |state, event, tx| handler(downcast(state), event, tx)));
        self
    }

    /// Runs `handler` for a pinch of two fingers. The result `true` stops the event.
    pub fn on_magnify<S: 'static>(mut self, handler: impl Fn(&mut S, MagnifyEvent, &mut Tx) -> bool + 'static) -> Self {
        self.0.handlers.magnify = Some(Rc::new(move |state, event, tx| handler(downcast(state), event, tx)));
        self
    }

    /// Runs `handler` for files of another program that a person drops on the element.
    pub fn on_drop_files<S: 'static>(mut self, handler: impl Fn(&mut S, &[PathBuf], &mut Tx) + 'static) -> Self {
        self.0.handlers.drop_files = Some(Rc::new(move |state, files, tx| handler(downcast(state), files, tx)));
        self
    }

    /// Runs `handler` with `true` when files come over the element, and with `false` when they leave it.
    pub fn on_drop_hover<S: 'static>(mut self, handler: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.0.handlers.drop_hover = Some(Rc::new(move |state, over, tx| handler(downcast(state), over, tx)));
        self
    }

    /// Runs `handler` for each move of the pointer over the element.
    pub fn on_pointer_move_local<S: 'static>(mut self, handler: impl Fn(&mut S, PointerEvent, &mut Tx) + 'static) -> Self {
        self.0.handlers.pointer_move = Some(Rc::new(move |state, event, tx| handler(downcast(state), event, tx)));
        self
    }
}

/// The connection between the two test doubles. It is not a part of the API of Rune.
#[doc(hidden)]
pub mod kit_seam {
    use super::*;

    /// Connects an element to the text that it edits.
    pub fn bind_edit<S: 'static>(mut el: El, edit: impl Fn(&mut S) -> &mut TextEdit + 'static) -> El {
        el.0.handlers.edit = Some(Rc::new(move |state| edit(downcast(state))));
        el
    }
}
