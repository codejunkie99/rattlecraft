//! Draws a page as an image for the screen.
//!
//! The preview uses the same [`Page`] values as the PDF writer, so it shows what the file
//! contains: the image, the marks, the background, the clip areas and the mirrored or
//! negative page.

use rayon::prelude::*;

use super::super::outline::FillRule;
use super::layout::{Page, Placed};
use super::pdf::paint_rgb;
use super::raster::{Span, average_surface};
use super::shape::{Paint, Rect, Shape, line, rect_outline};
use crate::rt_core::raster::Surface;
use crate::studio5::outline::Outline;

/// The largest side of a preview in pixels.
pub const MAX_PREVIEW: u32 = 8192;

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewOptions {
    /// The page fits in this box. The preview has the side ratio of the page.
    pub max_w: u32,
    pub max_h: u32,
    pub paper: [u8; 3],
    /// Shows the margins as a dashed line.
    pub margins: bool,
    /// Shows the trim box and the bleed box as thin lines.
    pub boxes: bool,
}

impl Default for PreviewOptions {
    fn default() -> Self {
        Self { max_w: 800, max_h: 800, paper: [255; 3], margins: true, boxes: false }
    }
}

#[derive(Clone, Debug)]
pub struct Preview {
    /// Opaque pixels.
    pub image: Surface,
    /// Pixels for each point of the page.
    pub scale: f64,
}

/// Draws one page. `images[i]` has the pixels for `Placed::image == i`. The size of an image
/// can differ from the size in the layout, so a smaller copy of the document is possible.
pub fn draw(page: &Page, images: &[&Surface], o: &PreviewOptions) -> Result<Preview, String> {
    let (max_w, max_h) = (o.max_w.clamp(1, MAX_PREVIEW), o.max_h.clamp(1, MAX_PREVIEW));
    if !(page.w > 0.0 && page.h > 0.0 && page.w.is_finite() && page.h.is_finite()) {
        return Err("The page size is not possible".into());
    }
    let scale = (max_w as f64 / page.w).min(max_h as f64 / page.h);
    let w = ((page.w * scale).round() as u32).clamp(1, max_w);
    let h = ((page.h * scale).round() as u32).clamp(1, max_h);
    let mut canvas = Canvas { w, h, scale, px: vec![[1.0f32; 3]; w as usize * h as usize] };
    if let Some((area, paint)) = page.background {
        canvas.shape(&Shape::fill(rect_outline(area), paint));
    }
    for placed in &page.images {
        let s = images.get(placed.image).ok_or("A page uses an image that does not exist")?;
        canvas.image(placed, s);
    }
    for shape in &page.shapes {
        canvas.shape(shape);
    }
    // The page is now white where the paper is free. The paper color multiplies all inks.
    let paper = o.paper.map(|v| v as f32 / 255.0);
    canvas.px.par_iter_mut().for_each(|p| {
        for i in 0..3 {
            let v = if page.negative { 1.0 - p[i] } else { p[i] };
            p[i] = v * paper[i];
        }
    });
    // The help lines are not a part of the page, so they keep their color on a negative.
    if o.margins {
        canvas.dashes(page.live, [0.25, 0.55, 0.95]);
    }
    if o.boxes {
        canvas.frame(page.trim, [0.1, 0.65, 0.3]);
        if page.bleed != page.trim {
            canvas.frame(page.bleed, [0.85, 0.2, 0.2]);
        }
    }
    if page.emulsion_down {
        canvas.px.par_chunks_mut(w as usize).for_each(|row| row.reverse());
    }
    let mut image = Surface::blank(w, h);
    image.data.par_chunks_mut(4).zip(canvas.px.par_iter()).for_each(|(o, p)| {
        for i in 0..3 {
            o[i] = (p[i].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
        o[3] = 255;
    });
    Ok(Preview { image, scale })
}

struct Canvas {
    w: u32,
    h: u32,
    scale: f64,
    px: Vec<[f32; 3]>,
}

impl Canvas {
    fn shape(&mut self, shape: &Shape) {
        self.fill(shape, paint_rgb(shape.paint).map(|v| v as f32));
    }

    fn fill(&mut self, shape: &Shape, color: [f32; 3]) {
        let k = self.scale as f32;
        // Only the pixels around the shape need a mask.
        let Some(b) = shape.bounds() else { return };
        let x0 = (b.x * self.scale).floor().clamp(0.0, self.w as f64) as u32;
        let y0 = (b.y * self.scale).floor().clamp(0.0, self.h as f64) as u32;
        let x1 = (b.right() * self.scale).ceil().clamp(0.0, self.w as f64) as u32;
        let y1 = (b.bottom() * self.scale).ceil().clamp(0.0, self.h as f64) as u32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let local = shape.filled_outline().map(|x, y| (x * k - x0 as f32, y * k - y0 as f32));
        let mask = local.fill(x1 - x0, y1 - y0, FillRule::NonZero);
        for y in 0..y1 - y0 {
            let row = (y0 + y) as usize * self.w as usize + x0 as usize;
            for x in 0..x1 - x0 {
                let a = mask.get(x, y) as f32 / 255.0;
                if a > 0.0 {
                    let p = &mut self.px[row + x as usize];
                    *p = std::array::from_fn(|i| p[i] + (color[i] - p[i]) * a);
                }
            }
        }
    }

    fn image(&mut self, placed: &Placed, s: &Surface) {
        let v = placed.visible();
        let sheet = Rect::new(0.0, 0.0, self.w as f64 / self.scale, self.h as f64 / self.scale);
        let v = v.intersect(sheet);
        if v.is_empty() || placed.src.w == 0 || placed.src.h == 0 || s.w == 0 || s.h == 0 {
            return;
        }
        let k = self.scale;
        let (x0, y0) = ((v.x * k).floor().max(0.0) as u32, (v.y * k).floor().max(0.0) as u32);
        let x1 = ((v.right() * k).ceil() as u32).clamp(x0, self.w);
        let y1 = ((v.bottom() * k).ceil() as u32).clamp(y0, self.h);
        // The source range of each pixel column and pixel row, and the part of the pixel that
        // the image covers.
        let side = placed.turns % 2 == 1;
        let place = |a: u32, b: u32, lo: f64, hi: f64, horizontal: bool| -> Vec<(Span, f32)> {
            (a..b)
                .map(|i| {
                    let (p, q) = ((i as f64 / k).max(lo), ((i + 1) as f64 / k).min(hi));
                    if q <= p {
                        return (Span::default(), 0.0);
                    }
                    let at = |t: f64| if horizontal { placed.unmap(t, v.y) } else { placed.unmap(v.x, t) };
                    let (m, n) = (at(p), at(q));
                    let along_x = horizontal != side;
                    let (m, n) = if along_x { (m.0, n.0) } else { (m.1, n.1) };
                    // The layout can have another image size than the surface.
                    let (start, len, full, real) = if along_x {
                        (placed.src.x, placed.src.w, placed.full.0, s.w)
                    } else {
                        (placed.src.y, placed.src.h, placed.full.1, s.h)
                    };
                    let f = real as f64 / full.max(1) as f64;
                    let (lo, hi) = (start as f64 * f, (start + len) as f64 * f);
                    let (m, n) = ((m * f).clamp(lo, hi), (n * f).clamp(lo, hi));
                    (Span::new(m, n, 0, real), ((q - p) * k) as f32)
                })
                .collect()
        };
        let columns = place(x0, x1, v.x, v.right(), true);
        let rows = place(y0, y1, v.y, v.bottom(), false);
        let (us, vs) = if side { (&rows, &columns) } else { (&columns, &rows) };
        let spans = |list: &[(Span, f32)]| list.iter().map(|s| s.0).collect::<Vec<_>>();
        let px = average_surface(s, &spans(us), &spans(vs));
        let stride = us.len();
        for (j, (_, cy)) in rows.iter().enumerate() {
            let line = (y0 as usize + j) * self.w as usize + x0 as usize;
            for (i, (_, cx)) in columns.iter().enumerate() {
                let c = if side { px[i * stride + j] } else { px[j * stride + i] };
                let cover = cx * cy;
                let p = &mut self.px[line + i];
                // The colors are premultiplied with the opacity.
                *p = std::array::from_fn(|n| p[n] * (1.0 - c[3] * cover) + c[n] * cover);
            }
        }
    }

    fn frame(&mut self, r: Rect, color: [f32; 3]) {
        let shape = Shape::stroke(rect_outline(r), Paint::Registration(1.0), 1.0 / self.scale);
        self.fill(&shape, color);
    }

    /// A dashed rectangle with dashes of 4 pixels.
    fn dashes(&mut self, r: Rect, color: [f32; 3]) {
        if r.is_empty() {
            return;
        }
        let mut o = Outline::new();
        let dash = 4.0 / self.scale;
        let steps = |len: f64| ((len / (2.0 * dash)).ceil() as usize).min(MAX_PREVIEW as usize);
        for i in 0..steps(r.w) {
            let a = r.x + i as f64 * 2.0 * dash;
            let b = (a + dash).min(r.right());
            line(&mut o, a, r.y, b, r.y);
            line(&mut o, a, r.bottom(), b, r.bottom());
        }
        for i in 0..steps(r.h) {
            let a = r.y + i as f64 * 2.0 * dash;
            let b = (a + dash).min(r.bottom());
            line(&mut o, r.x, a, r.x, b);
            line(&mut o, r.right(), a, r.right(), b);
        }
        self.fill(&Shape::stroke(o, Paint::Registration(1.0), 1.0 / self.scale), color);
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::{Art, Info, single};
    use super::super::marks::{Bars, PageText};
    use super::super::raster::luminance8;
    use super::super::setup::{PageSetup, PaperSize, ScaleMode};
    use super::super::shape::Edges;
    use super::*;
    use crate::rt_core::color::Rgba8;

    const RED: [u8; 4] = [220, 20, 30, 255];
    const GREEN: [u8; 4] = [10, 200, 40, 255];
    const BLUE: [u8; 4] = [20, 30, 210, 255];
    const GRAY: [u8; 4] = [120, 120, 120, 255];

    /// 100 x 50 pixels with another color in each quarter.
    fn quarters() -> Surface {
        let mut s = Surface::blank(100, 50);
        for y in 0..50 {
            for x in 0..100 {
                let c = [[RED, GREEN], [BLUE, GRAY]][(y / 25) as usize][(x / 50) as usize];
                s.set_pixel(x, y, Rgba8::new(c[0], c[1], c[2], c[3]));
            }
        }
        s
    }

    /// The image has 72 x 36 points in the center of a page with 144 x 72 points.
    fn page(change: impl Fn(&mut PageSetup)) -> Page {
        let mut setup =
            PageSetup { paper: PaperSize::Custom, custom: (144.0, 72.0), margins: Edges::default(), scale_mode: ScaleMode::PrintSize, ..PageSetup::default() };
        change(&mut setup);
        let text = PageText { label: String::new(), description: String::new() };
        single(&setup, &Art::new(100, 50, 100.0), Info { text: &text, bars: Bars::Rgb }).unwrap().pages.remove(0)
    }

    fn show(p: &Page) -> Surface {
        let o = PreviewOptions { max_w: 288, max_h: 1000, margins: false, ..PreviewOptions::default() };
        let v = draw(p, &[&quarters()], &o).unwrap();
        assert_eq!((v.image.w, v.image.h, v.scale), (288, 144, 2.0));
        v.image
    }

    fn at(s: &Surface, x: u32, y: u32) -> [u8; 4] {
        let i = (y * s.w + x) as usize * 4;
        s.data[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn the_image_is_at_its_place_on_the_page() {
        let s = show(&page(|_| {}));
        let white = [255; 4];
        // The image covers the pixels 72..216 and 36..108.
        assert_eq!([at(&s, 71, 60), at(&s, 216, 60), at(&s, 100, 35), at(&s, 100, 108)], [white; 4]);
        assert_eq!([at(&s, 72, 36), at(&s, 215, 36), at(&s, 72, 107), at(&s, 215, 107)], [RED, GREEN, BLUE, GRAY]);
        assert_eq!([at(&s, 143, 71), at(&s, 144, 71), at(&s, 143, 72), at(&s, 144, 72)], [RED, GREEN, BLUE, GRAY]);
    }

    #[test]
    fn film_options_change_the_whole_page() {
        let s = show(&page(|p| p.emulsion_down = true));
        assert_eq!([at(&s, 72, 36), at(&s, 215, 36)], [GREEN, RED]);
        let s = show(&page(|p| p.negative = true));
        assert_eq!(at(&s, 0, 0), [0, 0, 0, 255]);
        assert_eq!(at(&s, 72, 36), [35, 235, 225, 255]);
    }

    #[test]
    fn a_turned_image_follows_the_map_of_the_layout() {
        for turns in 0..4u8 {
            let mut p = page(|_| {});
            let i = &mut p.images[0];
            i.turns = turns;
            if turns % 2 == 1 {
                i.dst = Rect::new(54.0, 0.0, 36.0, 72.0);
                i.clip = i.dst;
            }
            let s = show(&p);
            for ((x, y), color) in [((25.0, 12.0), RED), ((75.0, 12.0), GREEN), ((25.0, 37.0), BLUE), ((75.0, 37.0), GRAY)] {
                let (u, v) = p.images[0].map(x, y);
                assert_eq!(at(&s, (u * 2.0) as u32, (v * 2.0) as u32), color, "{turns} {x} {y}");
            }
        }
    }

    #[test]
    fn the_paper_color_shows_under_the_ink() {
        let p = page(|p| p.border = 3.0);
        let o = PreviewOptions { max_w: 288, max_h: 144, paper: [250, 240, 200], margins: true, boxes: true };
        let s = draw(&p, &[&quarters()], &o).unwrap().image;
        assert_eq!(at(&s, 40, 20), [250, 240, 200, 255]);
        let c = at(&s, 90, 50);
        assert_eq!(c[0], (220.0f64 * 250.0 / 255.0).round() as u8);
        assert!(luminance8([c[0], c[1], c[2]]) < 90);
    }

    #[test]
    fn extreme_sizes_give_a_result_or_an_error() {
        let p = page(|_| {});
        let q = quarters();
        for (w, h) in [(0, 0), (1, 1), (1, 9000), (20_000, 3)] {
            let v = draw(&p, &[&q], &PreviewOptions { max_w: w, max_h: h, boxes: true, ..PreviewOptions::default() }).unwrap();
            assert!(v.image.w >= 1 && v.image.w <= w.max(1) && v.image.h >= 1 && v.image.h <= h.max(1));
        }
        assert!(draw(&p, &[], &PreviewOptions::default()).is_err());
        for (w, h) in [(0.0, 10.0), (f64::NAN, 10.0), (10.0, f64::INFINITY)] {
            assert!(draw(&Page { w, h, ..page(|_| {}) }, &[&q], &PreviewOptions::default()).is_err());
        }
    }
}
