//! Vector shapes, icons and pixel images.

use std::sync::{Arc, Mutex};

use crate::color::Color;
use crate::style::LineCap;

/// A list of lines, rectangles and polylines in the coordinates of the element that draws it.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub(crate) items: Vec<ShapeItem>,
}

#[derive(Clone, Debug)]
pub(crate) enum ShapeItem {
    Rect { rect: [f32; 4], color: Color },
    Stroke { points: Vec<[f32; 2]>, closed: bool, width: f32, cap: LineCap, color: Color },
}

impl Shape {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn line(self, from: [f32; 2], to: [f32; 2], width: f32, cap: LineCap, color: Color) -> Self {
        self.stroke_with(vec![from, to], false, width, cap, color)
    }

    /// Fills the rectangle `[x, y, width, height]`.
    pub fn rect(mut self, rect: [f32; 4], color: Color) -> Self {
        self.items.push(ShapeItem::Rect { rect, color });
        self
    }

    pub fn stroke_with(mut self, points: Vec<[f32; 2]>, closed: bool, width: f32, cap: LineCap, color: Color) -> Self {
        self.items.push(ShapeItem::Stroke { points, closed, width, cap, color });
        self
    }
}

/// An icon: the elements of an SVG file inside a square view box of the size `view`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Icon {
    pub name: &'static str,
    pub view: f32,
    pub body: &'static str,
}

/// An RGBA image with straight alpha. A copy shares the pixels.
#[derive(Clone, Debug, Default)]
pub struct Pixels {
    image: Arc<Mutex<Option<Arc<PixelData>>>>,
}

#[derive(Debug)]
pub(crate) struct PixelData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    /// An empty image. An element with an empty image draws no pixels.
    pub fn new() -> Self {
        Self::default()
    }

    /// Panics if the length of `rgba` is not `width * height * 4`: this is always a mistake in
    /// the application, and the harness must make it visible.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        assert_eq!(
            rgba.len(),
            width as usize * height as usize * 4,
            "Pixels::from_rgba: {width}x{height} needs four bytes for each pixel"
        );
        if width == 0 || height == 0 {
            return Self::new();
        }
        Self { image: Arc::new(Mutex::new(Some(Arc::new(PixelData { width, height, rgba })))) }
    }

    /// Copies the rectangles `[x, y, width, height]` from `src`, which has the complete picture. All elements with
    /// this image show the new pixels.
    pub fn update_rects(&self, width: u32, height: u32, src: &[u8], rects: &[[u32; 4]]) {
        let (w, h) = (width as usize, height as usize);
        assert_eq!(src.len(), w * h * 4, "Pixels::update_rects: {width}x{height} needs four bytes for each pixel");
        let mut image = self.image.lock().unwrap_or_else(|e| e.into_inner());
        let rgba = match image.as_ref().filter(|old| (old.width, old.height) == (width, height)) {
            None => src.to_vec(),
            Some(old) => {
                let mut rgba = old.rgba.clone();
                for [x, y, rw, rh] in rects.iter().map(|r| r.map(|v| v as usize)) {
                    for row in y..(y + rh).min(h) {
                        let (from, to) = ((row * w + x.min(w)) * 4, (row * w + (x + rw).min(w)) * 4);
                        rgba[from..to].copy_from_slice(&src[from..to]);
                    }
                }
                rgba
            }
        };
        *image = Some(Arc::new(PixelData { width, height, rgba }));
    }

    pub(crate) fn data(&self) -> Option<Arc<PixelData>> {
        self.image.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
