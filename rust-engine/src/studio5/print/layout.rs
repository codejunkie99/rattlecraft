//! Page layout: one image on a page, posters on many pages, several copies on one page and
//! contact sheets.
//!
//! A layout is a list of [`Page`] values. It has no pixels. The PDF writer and the preview
//! take the same pages and a list of images, so the preview shows what the file contains.

use super::marks::{Bars, Marks, PageText, cell_marks, overlap_ticks};
use super::raster::Ink;
use super::setup::{MAX_PAGE_PT, NO_BACKGROUND, Orientation, PageBox, PageSetup, PaperSize, Position, ScaleMode};
use super::shape::{Edges, Paint, PxRect, Rect, Shape, fit_text, rect_outline, text_outline, text_width};

/// PDF viewers do not accept a smaller page side.
pub const MIN_PAGE_PT: f64 = 3.0;
/// Limit for posters, copies and contact sheets.
pub const MAX_PAGES: usize = 2000;
const MAX_COPIES: usize = 1000;

/// The size of an image in pixels and on the paper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Art {
    pub w: u32,
    pub h: u32,
    /// Print size in points at a scale of 100 percent.
    pub print_w: f64,
    pub print_h: f64,
}

impl Art {
    /// `ppi` is the document resolution. Zero means that the file has no resolution. Then
    /// the size uses 72 pixels for each inch.
    pub fn new(w: u32, h: u32, ppi: f64) -> Self {
        let ppi = if ppi.is_finite() && ppi > 0.0 { ppi.clamp(0.01, 1e6) } else { 72.0 };
        Self { w: w.max(1), h: h.max(1), print_w: w.max(1) as f64 * 72.0 / ppi, print_h: h.max(1) as f64 * 72.0 / ppi }
    }

    pub fn full(&self) -> PxRect {
        PxRect::new(0, 0, self.w, self.h)
    }
}

/// An image on a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Index in the list of images.
    pub image: usize,
    /// Size of the complete image in pixels.
    pub full: (u32, u32),
    /// The pixels to draw.
    pub src: PxRect,
    /// The box of these pixels on the page, after the rotation.
    pub dst: Rect,
    /// The page area that shows the image.
    pub clip: Rect,
    /// Clockwise quarter turns.
    pub turns: u8,
}

impl Placed {
    /// The position of an image point on the page. Vector shapes of a document use this
    /// function to get page coordinates.
    pub fn map(&self, px: f64, py: f64) -> (f64, f64) {
        let u = (px - self.src.x as f64) / self.src.w.max(1) as f64;
        let v = (py - self.src.y as f64) / self.src.h.max(1) as f64;
        let (s, t) = match self.turns % 4 {
            0 => (u, v),
            1 => (1.0 - v, u),
            2 => (1.0 - u, 1.0 - v),
            _ => (v, 1.0 - u),
        };
        (self.dst.x + s * self.dst.w, self.dst.y + t * self.dst.h)
    }

    /// The image point at a position on the page.
    pub fn unmap(&self, x: f64, y: f64) -> (f64, f64) {
        let s = if self.dst.w > 0.0 { (x - self.dst.x) / self.dst.w } else { 0.0 };
        let t = if self.dst.h > 0.0 { (y - self.dst.y) / self.dst.h } else { 0.0 };
        let (u, v) = match self.turns % 4 {
            0 => (s, t),
            1 => (t, 1.0 - s),
            2 => (1.0 - s, 1.0 - t),
            _ => (1.0 - t, s),
        };
        (self.src.x as f64 + u * self.src.w as f64, self.src.y as f64 + v * self.src.h as f64)
    }

    /// The part of the image that the clip area shows, in points.
    pub fn visible(&self) -> Rect {
        self.dst.intersect(self.clip)
    }

    /// The source pixels that the clip area shows, with all partly visible pixels.
    pub fn visible_src(&self) -> Option<PxRect> {
        let v = self.visible();
        if v.is_empty() {
            return None;
        }
        let (a, b) = (self.unmap(v.x, v.y), self.unmap(v.right(), v.bottom()));
        // The tolerance keeps rounding errors from adding a row that nobody sees.
        let range = |p: f64, q: f64, start: u32, len: u32| {
            let lo = (p.min(q) + 1e-6).floor().clamp(start as f64, (start + len - 1) as f64) as u32;
            let hi = (p.max(q) - 1e-6).ceil().clamp((lo + 1) as f64, (start + len) as f64) as u32;
            (lo, hi - lo)
        };
        let (x, w) = range(a.0, b.0, self.src.x, self.src.w);
        let (y, h) = range(a.1, b.1, self.src.y, self.src.h);
        Some(PxRect::new(x, y, w, h))
    }

    /// The same image with another selection of source pixels. All pixels keep their place.
    pub fn cropped(&self, src: PxRect) -> Placed {
        let a = self.map(src.x as f64, src.y as f64);
        let b = self.map((src.x + src.w) as f64, (src.y + src.h) as f64);
        let dst = Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs());
        Placed { src, dst, ..*self }
    }

    /// Image pixels for each inch of paper, in the image directions x and y.
    pub fn ppi(&self) -> (f64, f64) {
        let (w, h) = if self.turns % 2 == 0 { (self.dst.w, self.dst.h) } else { (self.dst.h, self.dst.w) };
        (self.src.w as f64 * 72.0 / w.max(1e-9), self.src.h as f64 * 72.0 / h.max(1e-9))
    }
}

/// One sheet of paper.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// The page name in a PDF viewer.
    pub label: String,
    /// Size of the sheet.
    pub w: f64,
    pub h: f64,
    /// The finished size after the cut.
    pub trim: Rect,
    /// The trim box and the bleed.
    pub bleed: Rect,
    /// The area inside the margins.
    pub live: Rect,
    /// The area and the color of the background.
    pub background: Option<(Rect, Paint)>,
    pub images: Vec<Placed>,
    /// Vector objects above the images, in draw order.
    pub shapes: Vec<Shape>,
    /// Mirrors the complete page.
    pub emulsion_down: bool,
    /// Inverts the complete page.
    pub negative: bool,
    /// The ink of a separation page.
    pub ink: Option<Ink>,
}

impl Page {
    pub fn sheet(&self) -> Rect {
        Rect::new(0.0, 0.0, self.w, self.h)
    }

    /// Changes the color of the background and of all shapes.
    pub fn repaint(&mut self, change: impl Fn(Paint) -> Paint) {
        if let Some((_, paint)) = &mut self.background {
            *paint = change(*paint);
        }
        for s in &mut self.shapes {
            s.paint = change(s.paint);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub pages: Vec<Page>,
    /// The scale of the image from its print size. 1 is 100 percent.
    pub scale: f64,
    /// Size of the complete image on the paper in points.
    pub image: (f64, f64),
    /// Rows and columns of a poster.
    pub grid: (usize, usize),
    pub warnings: Vec<String>,
}

/// The texts and the kind of output for the marks.
#[derive(Clone, Copy)]
pub struct Info<'a> {
    pub text: &'a PageText,
    pub bars: Bars,
}

fn check_page(w: f64, h: f64) -> Result<(), String> {
    let ok = |v: f64| v.is_finite() && v > 0.0 && v <= MAX_PAGE_PT;
    if ok(w) && ok(h) { Ok(()) } else { Err(format!("The page size {w:.1} x {h:.1} pt is not possible")) }
}

/// The size of the paper with the orientation of the setup. `wide` is true when the content
/// is wider than high. `None` means that the page has the size of the image.
fn paper_size(setup: &PageSetup, wide: bool) -> Result<Option<(f64, f64)>, String> {
    let landscape = match setup.orientation {
        Orientation::Portrait => false,
        Orientation::Landscape => true,
        Orientation::Auto => wide,
    };
    let (w, h) = match setup.paper {
        PaperSize::Image => return Ok(None),
        PaperSize::Named(p) if landscape => (p.size_pt().1, p.size_pt().0),
        PaperSize::Named(p) => p.size_pt(),
        // A custom size has the direction that the user typed.
        PaperSize::Custom => setup.custom,
    };
    check_page(w, h)?;
    Ok(Some((w, h)))
}

fn live_area(page: Rect, margins: Edges) -> Result<Rect, String> {
    let live = page.inset(margins);
    if live.is_empty() { Err("The margins leave no space for the image".into()) } else { Ok(live) }
}

/// The scale factor for the image. `frame` is the free area. A page with the size of the
/// image has no frame, and the scales that need one give the print size.
fn scale_for(setup: &PageSetup, art: &Art, frame: Option<Rect>) -> Result<f64, String> {
    let fit = |f: Rect| (f.w / art.print_w).min(f.h / art.print_h);
    let s = match (setup.scale_mode, frame) {
        (ScaleMode::PrintSize, _) => 1.0,
        (ScaleMode::Percent, _) => setup.scale / 100.0,
        (ScaleMode::Size, _) => match (setup.print_w > 0.0, setup.print_h > 0.0) {
            (true, true) => (setup.print_w / art.print_w).min(setup.print_h / art.print_h),
            (true, false) => setup.print_w / art.print_w,
            (false, true) => setup.print_h / art.print_h,
            (false, false) => return Err("The scale `size` needs `printWidth` or `printHeight`".into()),
        },
        (ScaleMode::PagesWide, _) => return Err("The scale `pagesWide` is only for a poster on many pages".into()),
        (_, None) => 1.0,
        (ScaleMode::ShrinkToFit, Some(f)) => fit(f).min(1.0),
        (ScaleMode::Fit, Some(f)) => fit(f),
        (ScaleMode::Fill, Some(f)) => (f.w / art.print_w).max(f.h / art.print_h),
    };
    if s.is_finite() && s > 0.0 { Ok(s) } else { Err("The scale of the image is not possible".into()) }
}

/// The border lies on the inner side of the image edge, so the print size stays the same.
fn border(setup: &PageSetup, visible: Rect) -> Option<Shape> {
    let w = setup.border.min(visible.w / 2.0).min(visible.h / 2.0);
    (w > 0.0).then(|| Shape::stroke(rect_outline(visible.inset(Edges::all(w / 2.0))), Paint::Color(setup.border_color), w))
}

fn background(setup: &PageSetup, area: Rect) -> Option<(Rect, Paint)> {
    (setup.background != NO_BACKGROUND).then_some((area, Paint::Color(setup.background)))
}

/// One image on one page.
pub fn single(setup: &PageSetup, art: &Art, info: Info) -> Result<Layout, String> {
    let marks = Marks { setup, text: info.text, bars: info.bars };
    let b = Edges::all(setup.bleed);
    let mut warnings = Vec::new();
    let paper = paper_size(setup, art.print_w > art.print_h)?;
    let scale;
    let (page, dst, clip, bleed, trim, live);
    match (paper, setup.page_box) {
        (None, _) => {
            // The bleed is a part of the image. The sheet grows for the margins and the marks.
            scale = scale_for(setup, art, None)?;
            let (w, h) = (art.print_w * scale, art.print_h * scale);
            let ext = marks.extents(w - 2.0 * setup.bleed);
            let outside = setup.margins.max(Edges {
                top: ext.top - setup.bleed,
                right: ext.right - setup.bleed,
                bottom: ext.bottom - setup.bleed,
                left: ext.left - setup.bleed,
            });
            let image = Rect::new(outside.left, outside.top, w, h);
            let sheet = image.outset(outside);
            // The image keeps its size on a sheet with the smallest possible page size.
            page = (sheet.w.max(MIN_PAGE_PT), sheet.h.max(MIN_PAGE_PT));
            (dst, clip, bleed, trim, live) = (image, image, image, image.inset(b), image);
        }
        (Some((w, h)), PageBox::Trim) => {
            let ext = marks.extents(w).max(b);
            trim = Rect::new(ext.left, ext.top, w, h);
            let sheet = trim.outset(ext);
            page = (sheet.w, sheet.h);
            bleed = trim.outset(b);
            live = live_area(trim, setup.margins)?;
            let frame = if setup.margins.is_zero() { bleed } else { live };
            let fills = setup.scale_mode == ScaleMode::Fill;
            let area = if fills { frame } else { live };
            scale = scale_for(setup, art, Some(area))?;
            dst = position(setup, art, scale, area, (trim.x, trim.y));
            clip = if fills { frame } else { bleed };
            if setup.bleed > 0.0 && !dst.contains(bleed) {
                warnings.push("The image does not cover the bleed".into());
            }
        }
        (Some((w, h)), PageBox::Sheet) => {
            page = (w, h);
            let sheet = Rect::new(0.0, 0.0, w, h);
            live = live_area(sheet, setup.margins)?;
            scale = scale_for(setup, art, Some(live))?;
            dst = position(setup, art, scale, live, (0.0, 0.0));
            clip = if setup.scale_mode == ScaleMode::Fill { live } else { sheet };
            bleed = dst.intersect(clip);
            if bleed.is_empty() {
                return Err("The image is outside the paper".into());
            }
            trim = bleed.inset(b);
            if setup.scale_mode != ScaleMode::Fill && !sheet.contains(dst) {
                warnings.push("The image is larger than the paper or crosses its edge. The rest of the image is cut off".into());
            }
        }
    }
    check_page(page.0, page.1)?;
    if trim.is_empty() {
        return Err("The bleed is larger than the image".into());
    }
    let sheet = Rect::new(0.0, 0.0, page.0, page.1);
    if setup.has_marks() && !sheet.contains(trim.outset(marks.extents(trim.w)).grow(-3.0)) {
        warnings.push("The margins are too small for all marks. A part of the marks is cut off".into());
    }
    let placed = Placed { image: 0, full: (art.w, art.h), src: art.full(), dst, clip, turns: 0 };
    let mut shapes: Vec<Shape> = border(setup, placed.visible()).into_iter().collect();
    shapes.extend(marks.draw(trim));
    let paper_area = if paper.is_some() && setup.page_box == PageBox::Sheet { sheet } else { bleed };
    let page = Page {
        label: String::new(),
        w: page.0,
        h: page.1,
        trim,
        bleed,
        live,
        background: background(setup, paper_area),
        images: vec![placed],
        shapes,
        emulsion_down: setup.emulsion_down,
        negative: setup.negative,
        ink: None,
    };
    Ok(Layout { pages: vec![page], scale, image: (dst.w, dst.h), grid: (1, 1), warnings })
}

fn position(setup: &PageSetup, art: &Art, scale: f64, area: Rect, origin: (f64, f64)) -> Rect {
    let (w, h) = (art.print_w * scale, art.print_h * scale);
    match setup.position {
        Position::Center => {
            let (cx, cy) = area.center();
            Rect::new(cx - w / 2.0, cy - h / 2.0, w, h)
        }
        Position::Custom => Rect::new(origin.0 + setup.x, origin.1 + setup.y, w, h),
    }
}

/// The name of a tile: a letter for the row and a number for the column, for example `B3`.
pub fn tile_name(row: usize, column: usize) -> String {
    let mut n = row + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    format!("{}{}", letters.iter().rev().collect::<String>(), column + 1)
}

/// A poster: one image on many pages. Neighbor pages share the overlap.
pub fn tiles(setup: &PageSetup, art: &Art, info: Info) -> Result<Layout, String> {
    let options: &[Orientation] = match (setup.orientation, setup.paper) {
        (Orientation::Auto, PaperSize::Named(_)) => &[Orientation::Portrait, Orientation::Landscape],
        (Orientation::Landscape, _) => &[Orientation::Landscape],
        _ => &[Orientation::Portrait],
    };
    let mut best: Option<(TileGrid, PageSetup)> = None;
    for &orientation in options {
        let s = PageSetup { orientation, ..setup.clone() };
        let g = tile_grid(&s, art)?;
        if best.as_ref().is_none_or(|(b, _)| g.count() < b.count()) {
            best = Some((g, s));
        }
    }
    let (g, setup) = best.ok_or("No page orientation is possible")?;
    if g.count() > MAX_PAGES {
        return Err(format!("The poster needs {} pages. The limit is {MAX_PAGES} pages", g.count()));
    }
    let sheet = Rect::new(0.0, 0.0, g.page.0, g.page.1);
    let live = g.live;
    let mut out = Layout { scale: g.scale, image: (g.w, g.h), grid: (g.rows, g.cols), ..Layout::default() };
    for row in 0..g.rows {
        for col in 0..g.cols {
            let (x0, y0) = (col as f64 * g.step.0, row as f64 * g.step.1);
            let trim = Rect::new(live.x, live.y, live.w.min(g.w - x0), live.h.min(g.h - y0));
            let dst = Rect::new(live.x - x0, live.y - y0, g.w, g.h);
            let placed = Placed { image: 0, full: (art.w, art.h), src: art.full(), dst, clip: trim, turns: 0 };
            let name = tile_name(row, col);
            let place = format!("{name} (row {} of {}, column {} of {})", row + 1, g.rows, col + 1, g.cols);
            let label = if info.text.label.is_empty() { place } else { format!("{} — {place}", info.text.label) };
            let text = PageText { label, ..info.text.clone() };
            let marks = Marks { setup: &setup, text: &text, bars: info.bars };
            if row + col == 0 && setup.has_marks() && !sheet.contains(trim.outset(marks.extents(trim.w)).grow(-3.0)) {
                out.warnings.push("The margins are too small for all marks. A part of the marks is cut off".into());
            }
            // The border belongs to the poster, not to each page.
            let mut shapes = Vec::new();
            if let Some(b) = border(&setup, dst) {
                shapes.extend(clip_border(&b, dst, setup.border, trim));
            }
            shapes.extend(marks.draw(trim));
            if setup.corner_marks && setup.overlap > 0.0 {
                let mut xs = Vec::new();
                let mut ys = Vec::new();
                if col > 0 {
                    xs.push(live.x + setup.overlap);
                }
                if col + 1 < g.cols {
                    xs.push(live.x + g.step.0);
                }
                if row > 0 {
                    ys.push(live.y + setup.overlap);
                }
                if row + 1 < g.rows {
                    ys.push(live.y + g.step.1);
                }
                shapes.extend(overlap_ticks(trim, &xs, &ys, setup.mark_offset));
            }
            out.pages.push(Page {
                label: name,
                w: g.page.0,
                h: g.page.1,
                trim,
                bleed: trim,
                live,
                background: background(&setup, trim),
                images: vec![placed],
                shapes,
                emulsion_down: setup.emulsion_down,
                negative: setup.negative,
                ink: None,
            });
        }
    }
    Ok(out)
}

/// The parts of the poster border on one tile, as filled rectangles.
fn clip_border(border: &Shape, image: Rect, width: f64, area: Rect) -> Vec<Shape> {
    let w = width.min(image.w / 2.0).min(image.h / 2.0);
    [
        Rect::new(image.x, image.y, image.w, w),
        Rect::new(image.x, image.bottom() - w, image.w, w),
        Rect::new(image.x, image.y + w, w, image.h - 2.0 * w),
        Rect::new(image.right() - w, image.y + w, w, image.h - 2.0 * w),
    ]
    .into_iter()
    .map(|r| r.intersect(area))
    .filter(|r| !r.is_empty())
    .map(|r| Shape::fill(rect_outline(r), border.paint))
    .collect()
}

struct TileGrid {
    page: (f64, f64),
    live: Rect,
    step: (f64, f64),
    rows: usize,
    cols: usize,
    w: f64,
    h: f64,
    scale: f64,
}

impl TileGrid {
    fn count(&self) -> usize {
        self.rows.saturating_mul(self.cols)
    }
}

fn tile_grid(setup: &PageSetup, art: &Art) -> Result<TileGrid, String> {
    let page = paper_size(setup, false)?.ok_or("Choose a paper size for the pages of the poster")?;
    let live = live_area(Rect::new(0.0, 0.0, page.0, page.1), setup.margins)?;
    let step = (live.w - setup.overlap, live.h - setup.overlap);
    if step.0 < 1.0 || step.1 < 1.0 {
        return Err("The overlap is larger than the area inside the margins".into());
    }
    let scale = match setup.scale_mode {
        ScaleMode::PagesWide => (setup.pages_wide.max(1) as f64 * step.0 + setup.overlap) / art.print_w,
        ScaleMode::PrintSize | ScaleMode::Percent | ScaleMode::Size => scale_for(setup, art, None)?,
        // The other scales refer to one page.
        _ => 1.0,
    };
    let (w, h) = (art.print_w * scale, art.print_h * scale);
    // A rest below 1/1000 point needs no page of its own.
    let count = |size: f64, step: f64| ((size - setup.overlap - 1e-3) / step).ceil().clamp(1.0, 1e6) as usize;
    Ok(TileGrid { page, live, step, rows: count(h, step.1), cols: count(w, step.0), w, h, scale })
}

/// How an image goes into a cell with another side ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellFit {
    /// Covers the cell and cuts off the rest. False shows the complete image.
    pub fill: bool,
    /// Turns the image when it then uses more of the cell.
    pub rotate: bool,
}

/// Places an image in the center of a cell.
pub fn place_in_cell(image: usize, art: &Art, cell: Rect, fit: CellFit) -> Placed {
    let turned = fit.rotate && (art.print_w > art.print_h) != (cell.w > cell.h) && art.print_w != art.print_h && cell.w != cell.h;
    let (w, h) = if turned { (art.print_h, art.print_w) } else { (art.print_w, art.print_h) };
    let (sx, sy) = (cell.w / w, cell.h / h);
    let s = if fit.fill { sx.max(sy) } else { sx.min(sy) };
    let (cx, cy) = cell.center();
    let dst = Rect::new(cx - w * s / 2.0, cy - h * s / 2.0, w * s, h * s);
    Placed { image, full: (art.w, art.h), src: art.full(), dst, clip: cell, turns: turned as u8 }
}

/// Copies of one size in a picture package.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Copies {
    pub count: usize,
    pub w: f64,
    pub h: f64,
}

/// Layouts of the picture package in inches, for a free area of 8 x 10 inches.
pub const PACKAGES: &[(&str, &[(usize, f64, f64)])] = &[
    ("(2) 5x7", &[(2, 5.0, 7.0)]),
    ("(1) 5x7, (2) 3.5x5", &[(1, 5.0, 7.0), (2, 3.5, 5.0)]),
    ("(1) 5x7, (2) 2.5x3.5, (4) 2x2.5", &[(1, 5.0, 7.0), (2, 2.5, 3.5), (4, 2.0, 2.5)]),
    ("(4) 4x5", &[(4, 4.0, 5.0)]),
    ("(4) 3.5x5", &[(4, 3.5, 5.0)]),
    ("(2) 4x5, (4) 2.5x3.5", &[(2, 4.0, 5.0), (4, 2.5, 3.5)]),
    ("(8) 2.5x3.5", &[(8, 2.5, 3.5)]),
    ("(9) 2.5x3.25", &[(9, 2.5, 3.25)]),
    ("(16) 2x2.5", &[(16, 2.0, 2.5)]),
    ("(20) 2x2", &[(20, 2.0, 2.0)]),
];

/// The arrangement of a picture package.
#[derive(Clone, Debug, PartialEq)]
pub enum Arrangement {
    /// Equal cells that fill the area inside the margins.
    Grid { rows: u32, columns: u32 },
    /// Copies with fixed sizes, on as few pages as possible.
    Sizes(Vec<Copies>),
}

/// Several copies of one image on one page. Fixed sizes can need more pages.
pub fn package(setup: &PageSetup, art: &Art, arrangement: &Arrangement, gap: f64, fit: CellFit, info: Info) -> Result<Layout, String> {
    let page = paper_size(setup, false)?.ok_or("Choose a paper size for the picture package")?;
    let sheet = Rect::new(0.0, 0.0, page.0, page.1);
    let live = live_area(sheet, setup.margins)?;
    if !gap.is_finite() || gap < 0.0 {
        return Err("The gap between the copies is not possible".into());
    }
    let sheets = match arrangement {
        Arrangement::Grid { rows, columns } => vec![grid_cells(live, *rows, *columns, gap)?],
        Arrangement::Sizes(copies) => {
            let total = copies.iter().fold(0usize, |n, c| n.saturating_add(c.count));
            if total == 0 || total > MAX_COPIES {
                return Err(format!("A picture package needs 1 to {MAX_COPIES} copies"));
            }
            let mut sizes: Vec<(f64, f64)> = Vec::with_capacity(total);
            for c in copies {
                if !(c.w.is_finite() && c.h.is_finite() && c.w >= 1.0 && c.h >= 1.0) {
                    return Err("The size of a copy is not possible".into());
                }
                sizes.extend(std::iter::repeat_n((c.w, c.h), c.count));
            }
            pack(&sizes, live, gap)?
        }
    };
    let mut out = Layout { grid: (1, 1), ..Layout::default() };
    if let Arrangement::Grid { rows, columns } = arrangement {
        out.grid = (*rows as usize, *columns as usize);
    }
    let first = place_in_cell(0, art, sheets[0][0], fit);
    out.image = (first.dst.w, first.dst.h);
    out.scale = if first.turns == 0 { first.dst.w } else { first.dst.h } / art.print_w;
    let n = sheets.len();
    for (i, cells) in sheets.into_iter().enumerate() {
        let images: Vec<Placed> = cells.iter().map(|c| place_in_cell(0, art, *c, fit)).collect();
        let mut shapes: Vec<Shape> = images.iter().filter_map(|p| border(setup, p.visible())).collect();
        // The cut lines follow the visible part of each image.
        let cuts: Vec<Rect> = images.iter().map(Placed::visible).collect();
        if setup.corner_marks {
            shapes.extend(cell_marks(&cuts, 2.0, sheet));
        }
        let rest = PageSetup { corner_marks: false, bleed: 0.0, ..setup.clone() };
        shapes.extend(Marks { setup: &rest, text: info.text, bars: info.bars }.draw(live));
        out.pages.push(Page {
            label: (i + 1).to_string(),
            w: page.0,
            h: page.1,
            trim: sheet,
            bleed: sheet,
            live,
            background: background(setup, sheet),
            images,
            shapes,
            emulsion_down: setup.emulsion_down,
            negative: setup.negative,
            ink: None,
        });
    }
    if n > 1 {
        out.warnings.push(format!("The copies need {n} pages"));
    }
    Ok(out)
}

fn grid_cells(live: Rect, rows: u32, columns: u32, gap: f64) -> Result<Vec<Rect>, String> {
    if rows == 0 || columns == 0 || rows as usize * columns as usize > MAX_COPIES {
        return Err(format!("A picture package needs 1 to {MAX_COPIES} copies"));
    }
    let w = (live.w - gap * (columns - 1) as f64) / columns as f64;
    let h = (live.h - gap * (rows - 1) as f64) / rows as f64;
    if w < 1.0 || h < 1.0 {
        return Err("The gaps leave no space for the copies".into());
    }
    let cell = |i: u32| {
        let (row, col) = ((i / columns) as f64, (i % columns) as f64);
        Rect::new(live.x + col * (w + gap), live.y + row * (h + gap), w, h)
    };
    Ok((0..rows * columns).map(cell).collect())
}

/// Packs rectangles on as few sheets as possible. No fast method is the best for all sizes, so
/// the function tries several directions, orders and rules and keeps the best result. The result
/// depends only on the input.
fn pack(sizes: &[(f64, f64)], area: Rect, gap: f64) -> Result<Vec<Vec<Rect>>, String> {
    type Key = fn(f64, f64) -> f64;
    const ORDERS: [Key; 3] = [|w, h| w * h, |w, h| w.max(h), |w, h| w.min(h)];
    // The score of a place: a smaller value is better.
    type Score = fn(free: Rect, w: f64, h: f64) -> (f64, f64);
    const RULES: [Score; 3] = [
        |f, w, h| ((f.w - w).min(f.h - h), (f.w - w).max(f.h - h)),
        |f, _, h| (f.y + h, f.x),
        |f, w, _| (f.x + w, f.y),
    ];
    // Copies of one size usually fit best when all have the same direction. Each bit of a mask
    // turns one size. With many copies or many sizes the search would take too long.
    let mut distinct: Vec<(f64, f64)> = Vec::new();
    for s in sizes {
        if !distinct.contains(s) {
            distinct.push(*s);
        }
    }
    let masks = if sizes.len() <= 100 && distinct.len() <= 4 { 1usize << distinct.len() } else { 1 };
    // No result can use fewer sheets than the total area needs.
    let used: f64 = sizes.iter().map(|(w, h)| w * h).sum();
    let fewest = (used / (area.w * area.h).max(1e-9) - 1e-6).ceil().max(1.0) as usize;
    let mut best: Option<Vec<Vec<Rect>>> = None;
    for mask in 0..=masks {
        // The last round lets each copy choose its direction.
        let free_turn = mask == masks;
        let turned = |s: &(f64, f64)| {
            let n = distinct.iter().position(|d| d == s).unwrap_or(0);
            if !free_turn && n < 4 && mask >> n & 1 == 1 { (s.1, s.0) } else { *s }
        };
        for key in ORDERS {
            let mut order: Vec<(f64, f64)> = sizes.iter().map(turned).collect();
            order.sort_by(|a, b| key(b.0, b.1).total_cmp(&key(a.0, a.1)));
            for rule in RULES {
                let sheets = pack_with(&order, area, gap, free_turn, rule)?;
                if sheets.len() <= fewest {
                    return Ok(sheets);
                }
                if best.as_ref().is_none_or(|b| sheets.len() < b.len()) {
                    best = Some(sheets);
                }
            }
        }
    }
    best.ok_or_else(|| "The package has no copies".into())
}

/// The free area of a sheet is a list of the largest free rectangles. They can overlap.
/// `free_turn` compares both directions of each copy. Without it, a copy turns only when it does
/// not fit in its own direction.
fn pack_with(
    sizes: &[(f64, f64)],
    area: Rect,
    gap: f64,
    free_turn: bool,
    rule: fn(Rect, f64, f64) -> (f64, f64),
) -> Result<Vec<Vec<Rect>>, String> {
    const E: f64 = 1e-6;
    // Each item takes its size and the gap. The last gap can lie outside the area.
    let whole = Rect::new(area.x, area.y, area.w + gap, area.h + gap);
    let search = |free: &[Rect], directions: &[(f64, f64)]| {
        let mut best: Option<((f64, f64), Rect)> = None;
        for f in free {
            for &(iw, ih) in directions {
                if iw <= f.w + E && ih <= f.h + E {
                    let score = rule(*f, iw, ih);
                    if best.is_none_or(|(s, _)| score.0 < s.0 - E || (score.0 < s.0 + E && score.1 < s.1 - E)) {
                        best = Some((score, Rect::new(f.x, f.y, iw, ih)));
                    }
                }
            }
        }
        best.map(|b| b.1)
    };
    let find = |free: &[Rect], w: f64, h: f64| {
        if free_turn {
            search(free, &[(w, h), (h, w)])
        } else {
            search(free, &[(w, h)]).or_else(|| search(free, &[(h, w)]))
        }
    };
    // The free rectangles and the cells of each sheet.
    let mut sheets: Vec<(Vec<Rect>, Vec<Rect>)> = Vec::new();
    for &(w, h) in sizes {
        let (w, h) = (w + gap, h + gap);
        let mut place = sheets.iter().enumerate().find_map(|(n, (free, _))| find(free, w, h).map(|r| (n, r)));
        if place.is_none() {
            sheets.push((vec![whole], Vec::new()));
            place = find(&[whole], w, h).map(|r| (sheets.len() - 1, r));
        }
        let (n, r) = place.ok_or("A copy is larger than the area inside the margins")?;
        let (free, cells) = &mut sheets[n];
        cells.push(Rect::new(r.x, r.y, r.w - gap, r.h - gap));
        let mut next: Vec<Rect> = Vec::new();
        for f in free.iter() {
            let shared = f.intersect(r);
            if shared.w <= E || shared.h <= E {
                next.push(*f);
                continue;
            }
            next.extend([
                Rect::new(f.x, f.y, r.x - f.x, f.h),
                Rect::new(r.right(), f.y, f.right() - r.right(), f.h),
                Rect::new(f.x, f.y, f.w, r.y - f.y),
                Rect::new(f.x, r.bottom(), f.w, f.bottom() - r.bottom()),
            ]);
        }
        next.retain(|f| f.w > E && f.h > E);
        // A free rectangle inside another one gives no new place.
        let covered = |k: usize, f: Rect| {
            next.iter().enumerate().any(|(m, g)| m != k && g.contains(f) && (!f.contains(*g) || m < k))
        };
        *free = next.iter().enumerate().filter(|(k, f)| !covered(*k, **f)).map(|(_, f)| *f).collect();
    }
    Ok(sheets.into_iter().map(|(_, cells)| cells).collect())
}

/// One image of a contact sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetItem {
    pub caption: String,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContactOptions {
    pub rows: u32,
    pub columns: u32,
    /// Space between the images in points.
    pub gap: f64,
    /// Text size of the captions in points. Zero gives no captions.
    pub caption_size: f64,
    /// A line of text at the top of each page.
    pub title: String,
    pub fit: CellFit,
}

impl Default for ContactOptions {
    fn default() -> Self {
        Self { rows: 6, columns: 5, gap: 9.0, caption_size: 7.0, title: String::new(), fit: CellFit { fill: false, rotate: false } }
    }
}

/// A contact sheet: small images in a grid, with captions. The value `image` of each placed
/// image is the index in `items`.
pub fn contact_sheet(setup: &PageSetup, items: &[SheetItem], o: &ContactOptions) -> Result<Layout, String> {
    let page = paper_size(setup, false)?.ok_or("Choose a paper size for the contact sheet")?;
    let sheet = Rect::new(0.0, 0.0, page.0, page.1);
    let mut live = live_area(sheet, setup.margins)?;
    if items.is_empty() {
        return Err("A contact sheet needs one image or more".into());
    }
    if !(1..=100).contains(&o.rows) || !(1..=100).contains(&o.columns) {
        return Err("A contact sheet has 1 to 100 rows and columns".into());
    }
    if !(o.caption_size.is_finite() && (0.0..=72.0).contains(&o.caption_size) && o.gap.is_finite() && o.gap >= 0.0) {
        return Err("The text size or the gap of the contact sheet is not possible".into());
    }
    let per_page = (o.rows * o.columns) as usize;
    let count = items.len().div_ceil(per_page);
    if count > MAX_PAGES {
        return Err(format!("The contact sheet needs {count} pages. The limit is {MAX_PAGES} pages"));
    }
    const TITLE: f64 = 11.0;
    let title_at = live;
    if !o.title.is_empty() {
        live = live.inset(Edges { top: TITLE * 1.8, ..Edges::default() });
    }
    let caption_h = o.caption_size * 1.5;
    let cell_w = (live.w - o.gap * (o.columns - 1) as f64) / o.columns as f64;
    let cell_h = (live.h - o.gap * (o.rows - 1) as f64) / o.rows as f64 - caption_h;
    if cell_w < 1.0 || cell_h < 1.0 {
        return Err("The page is too small for this number of images".into());
    }
    let mut out = Layout { grid: (o.rows as usize, o.columns as usize), image: (cell_w, cell_h), scale: 1.0, ..Layout::default() };
    for (n, group) in items.chunks(per_page).enumerate() {
        let mut images = Vec::with_capacity(group.len());
        let mut shapes = Vec::new();
        if !o.title.is_empty() {
            let title = fit_text(&o.title, TITLE, title_at.w);
            shapes.push(Shape::fill(text_outline(&title, TITLE, title_at.x, title_at.y + TITLE), Paint::Registration(1.0)));
        }
        for (i, item) in group.iter().enumerate() {
            let (row, col) = (i / o.columns as usize, i % o.columns as usize);
            let x = live.x + col as f64 * (cell_w + o.gap);
            let y = live.y + row as f64 * (cell_h + caption_h + o.gap);
            let art = Art::new(item.w, item.h, 72.0);
            let placed = place_in_cell(n * per_page + i, &art, Rect::new(x, y, cell_w, cell_h), o.fit);
            shapes.extend(border(setup, placed.visible()));
            images.push(placed);
            if o.caption_size > 0.0 && !item.caption.is_empty() {
                let text = fit_text(&item.caption, o.caption_size, cell_w);
                let tx = x + (cell_w - text_width(&text, o.caption_size)) / 2.0;
                shapes.push(Shape::fill(
                    text_outline(&text, o.caption_size, tx, y + cell_h + o.caption_size * 1.2),
                    Paint::Registration(1.0),
                ));
            }
        }
        shapes.retain(|s| !s.outline.is_empty());
        out.pages.push(Page {
            label: (n + 1).to_string(),
            w: page.0,
            h: page.1,
            trim: sheet,
            bleed: sheet,
            live,
            background: background(setup, sheet),
            images,
            shapes,
            emulsion_down: setup.emulsion_down,
            negative: setup.negative,
            ink: None,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::paper::find;
    use super::*;

    const NO_TEXT: &PageText = &PageText { label: String::new(), description: String::new() };
    const RGB: Info = Info { text: NO_TEXT, bars: Bars::Rgb };

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn a4() -> PageSetup {
        PageSetup { paper: PaperSize::Named(find("A4").unwrap()), ..PageSetup::default() }
    }

    #[test]
    fn the_print_size_comes_from_the_resolution() {
        // 1200 x 900 pixels at 300 ppi are 4 x 3 inches.
        let art = Art::new(1200, 900, 300.0);
        let l = single(&PageSetup::default(), &art, RGB).unwrap();
        assert_eq!((l.scale, l.image), (1.0, (288.0, 216.0)));
        let p = &l.pages[0];
        assert_eq!((p.w, p.h), (612.0, 792.0));
        assert_eq!(p.images[0].dst, Rect::new(162.0, 288.0, 288.0, 216.0));
        assert_eq!(p.images[0].ppi(), (300.0, 300.0));
        // A file without a resolution uses 72 ppi.
        assert_eq!(Art::new(72, 144, 0.0).print_h, 144.0);
        assert_eq!(Art::new(72, 144, f64::NAN).print_h, 144.0);
    }

    #[test]
    fn each_scale_mode_gives_the_expected_size() {
        let art = Art::new(3000, 1000, 100.0); // 2160 x 720 pt
        let with = |mode, f: fn(&mut PageSetup)| {
            let mut s = PageSetup { scale_mode: mode, ..PageSetup::default() };
            f(&mut s);
            single(&s, &art, RGB).unwrap()
        };
        let none = |_: &mut PageSetup| {};
        assert!(near(with(ScaleMode::ShrinkToFit, none).image.0, 540.0));
        assert!(near(with(ScaleMode::Fit, none).image.0, 540.0));
        assert!(near(with(ScaleMode::Fill, none).image.1, 720.0));
        assert!(near(with(ScaleMode::Percent, |s| s.scale = 50.0).image.0, 1080.0));
        assert!(near(with(ScaleMode::Size, |s| s.print_h = 100.0).image.0, 300.0));
        assert!(near(with(ScaleMode::Size, |s| (s.print_w, s.print_h) = (30.0, 100.0)).image.1, 10.0));
        let l = with(ScaleMode::PrintSize, none);
        assert_eq!(l.image.0, 2160.0);
        assert!(l.warnings[0].contains("cut off"));
        let s = PageSetup { scale_mode: ScaleMode::Size, ..PageSetup::default() };
        assert!(single(&s, &art, RGB).unwrap_err().contains("printWidth"));
        // A small image does not become larger with `shrinkToFit`, but with `fit`.
        let small = Art::new(100, 100, 100.0);
        assert_eq!(single(&PageSetup::default(), &small, RGB).unwrap().scale, 1.0);
        let s = PageSetup { scale_mode: ScaleMode::Fit, ..PageSetup::default() };
        assert_eq!(single(&s, &small, RGB).unwrap().image.0, 540.0);
    }

    #[test]
    fn the_position_and_the_orientation_change_the_page() {
        let art = Art::new(144, 72, 72.0);
        let s = PageSetup { position: Position::Custom, x: 10.0, y: 20.0, orientation: Orientation::Landscape, ..a4() };
        let p = single(&s, &art, RGB).unwrap().pages.remove(0);
        assert_eq!(p.images[0].dst, Rect::new(10.0, 20.0, 144.0, 72.0));
        assert!(p.w > p.h);
        let s = PageSetup { orientation: Orientation::Auto, ..a4() };
        assert!(single(&s, &art, RGB).unwrap().pages[0].w > 800.0);
        assert!(single(&s, &Art::new(72, 144, 72.0), RGB).unwrap().pages[0].w < 600.0);
        // The center uses the area inside the margins.
        let s = PageSetup { margins: Edges { left: 200.0, ..Edges::default() }, ..PageSetup::default() };
        let p = single(&s, &art, RGB).unwrap().pages.remove(0);
        assert!(near(p.images[0].dst.center().0, 200.0 + 412.0 / 2.0));
        let s = PageSetup { position: Position::Custom, x: 5000.0, ..PageSetup::default() };
        assert!(single(&s, &art, RGB).unwrap_err().contains("outside the paper"));
    }

    #[test]
    fn a_page_with_the_size_of_the_image_grows_for_marks_and_keeps_the_boxes() {
        let art = Art::new(600, 400, 72.0);
        let p = single(&PageSetup::for_export(), &art, RGB).unwrap().pages.remove(0);
        assert_eq!((p.w, p.h, p.trim, p.bleed), (600.0, 400.0, p.sheet(), p.sheet()));
        let s = PageSetup { bleed: 9.0, corner_marks: true, ..PageSetup::for_export() };
        let p = single(&s, &art, RGB).unwrap().pages.remove(0);
        // Offset 7.2, band 18 and edge 3 outside of the bleed.
        assert!(near(p.w, 600.0 + 2.0 * 28.2));
        assert!(near(p.bleed.x, 28.2) && near(p.bleed.w, 600.0));
        assert!(near(p.trim.x, 37.2) && near(p.trim.w, 582.0));
        // A page below the limit of PDF viewers gets a larger sheet. The image keeps its size.
        let p = single(&PageSetup::for_export(), &Art::new(1, 1, 72.0), RGB).unwrap().pages.remove(0);
        assert_eq!((p.w, p.h), (3.0, 3.0));
        assert_eq!(p.trim, Rect::new(0.0, 0.0, 1.0, 1.0));
        let s = PageSetup { bleed: 300.0, ..PageSetup::for_export() };
        assert!(single(&s, &art, RGB).unwrap_err().contains("bleed"));
    }

    #[test]
    fn a_trimmed_page_gets_a_larger_sheet() {
        let art = Art::new(900, 900, 72.0);
        let s = PageSetup {
            page_box: PageBox::Trim,
            margins: Edges::default(),
            scale_mode: ScaleMode::Fill,
            bleed: 8.5,
            corner_marks: true,
            ..a4()
        };
        let l = single(&s, &art, RGB).unwrap();
        let p = &l.pages[0];
        assert!((p.trim.w - 595.2756).abs() < 1e-3);
        assert!(near(p.bleed.w, p.trim.w + 17.0));
        assert!(p.images[0].dst.contains(p.bleed), "the image covers the bleed");
        assert_eq!(p.images[0].clip, p.bleed);
        assert!(p.sheet().contains(p.bleed) && p.w > p.bleed.w);
        assert!(l.warnings.is_empty());
        let s = PageSetup { scale_mode: ScaleMode::PrintSize, ..s };
        assert!(single(&s, &Art::new(100, 100, 72.0), RGB).unwrap().warnings[0].contains("bleed"));
    }

    #[test]
    fn a_placed_image_maps_points_in_both_directions() {
        for turns in 0..4 {
            let p = Placed {
                image: 0,
                full: (100, 100),
                src: PxRect::new(10, 20, 30, 40),
                dst: Rect::new(100.0, 200.0, 60.0, 90.0),
                clip: Rect::new(0.0, 0.0, 500.0, 500.0),
                turns,
            };
            for (x, y) in [(10.0, 20.0), (40.0, 60.0), (17.5, 33.25)] {
                let (a, b) = p.map(x, y);
                let (u, v) = p.unmap(a, b);
                assert!(near(u, x) && near(v, y), "{turns}: {u} {v}");
            }
            assert_eq!(p.visible_src(), Some(p.src));
            let part = p.cropped(PxRect::new(15, 30, 10, 5));
            for (x, y) in [(15.0, 30.0), (25.0, 35.0)] {
                let (a, b) = (p.map(x, y), part.map(x, y));
                assert!(near(a.0, b.0) && near(a.1, b.1), "cropped pixels stay in place");
            }
        }
        // One clockwise turn moves the top left corner to the top right corner.
        let p = Placed { image: 0, full: (4, 2), src: PxRect::new(0, 0, 4, 2), dst: Rect::new(0.0, 0.0, 2.0, 4.0), clip: Rect::default(), turns: 1 };
        assert_eq!(p.map(0.0, 0.0), (2.0, 0.0));
        assert_eq!(p.visible_src(), None);
    }

    #[test]
    fn visible_pixels_follow_the_clip_area() {
        let p = Placed {
            image: 0,
            full: (100, 100),
            src: PxRect::new(0, 0, 100, 100),
            dst: Rect::new(0.0, 0.0, 100.0, 100.0),
            clip: Rect::new(10.0, 20.5, 30.0, 10.0),
            turns: 0,
        };
        assert_eq!(p.visible_src(), Some(PxRect::new(10, 20, 30, 11)));
        let r = Placed { turns: 2, ..p };
        assert_eq!(r.visible_src(), Some(PxRect::new(60, 69, 30, 11)));
    }

    #[test]
    fn tiles_cover_the_poster_and_share_the_overlap() {
        let art = Art::new(3000, 2000, 100.0); // 2160 x 1440 pt
        let s = PageSetup { orientation: Orientation::Portrait, ..PageSetup::for_tiles() };
        let l = tiles(&s, &art, RGB).unwrap();
        // Live area 540 x 720, step 504 x 684.
        assert_eq!(l.grid, (3, 5));
        assert_eq!(l.pages.len(), 15);
        let mut covered = vec![false; 3000 * 2000];
        for (i, p) in l.pages.iter().enumerate() {
            let img = &p.images[0];
            assert!(p.live.contains(p.trim) && img.dst.contains(p.trim));
            assert_eq!(img.ppi().0.round(), 100.0);
            let v = img.visible_src().unwrap();
            for y in v.y..v.y + v.h {
                covered[(y * 3000 + v.x) as usize..(y * 3000 + v.x + v.w) as usize].fill(true);
            }
            if i % 5 != 4 {
                // The right edge of a page and the left edge of the next page show the same strip.
                let next = &l.pages[i + 1];
                let (a, b) = (img.unmap(p.trim.right(), 100.0).0, next.images[0].unmap(next.trim.x, 100.0).0);
                assert!(near((a - b) * 0.72, 36.0), "{a} {b}");
            }
        }
        assert!(covered.into_iter().all(|c| c));
        assert_eq!((l.pages[0].label.as_str(), l.pages[14].label.as_str()), ("A1", "C5"));
    }

    #[test]
    fn tiles_use_the_orientation_with_fewer_pages() {
        let art = Art::new(2100, 700, 72.0);
        let s = PageSetup::for_tiles();
        let l = tiles(&s, &art, RGB).unwrap();
        // Landscape: live 720 x 540 and step 684 x 504, so 3.04 columns and 1.3 rows give 4 x 2.
        // Portrait: live 540 x 720 and step 504 x 684, so 4.1 columns and 1 row give 5 x 1.
        assert_eq!(l.grid, (1, 5));
        assert!(l.pages[0].w < l.pages[0].h);
        let wide = PageSetup { scale_mode: ScaleMode::PagesWide, pages_wide: 3, ..s.clone() };
        let l = tiles(&wide, &art, RGB).unwrap();
        assert_eq!(l.grid.1, 3);
        let last = &l.pages[2];
        assert!(near(last.trim.w, last.live.w), "the last column is full");
        // A poster that has exactly the size of one page needs one page.
        let one = Art::new(540, 720, 72.0);
        let l = tiles(&PageSetup { orientation: Orientation::Portrait, ..s.clone() }, &one, RGB).unwrap();
        assert_eq!(l.pages.len(), 1);
        let huge = PageSetup { scale_mode: ScaleMode::Percent, scale: 100_000.0, ..s.clone() };
        assert!(tiles(&huge, &art, RGB).unwrap_err().contains("The limit"));
        assert!(tiles(&PageSetup { overlap: 600.0, ..s.clone() }, &art, RGB).unwrap_err().contains("overlap"));
        assert!(tiles(&PageSetup { paper: PaperSize::Image, ..s }, &art, RGB).unwrap_err().contains("paper"));
    }

    #[test]
    fn tile_names_continue_after_z() {
        assert_eq!(tile_name(0, 0), "A1");
        assert_eq!(tile_name(25, 11), "Z12");
        assert_eq!(tile_name(26, 0), "AA1");
        assert_eq!(tile_name(701, 0), "ZZ1");
        assert_eq!(tile_name(702, 0), "AAA1");
    }

    const FILL: CellFit = CellFit { fill: true, rotate: true };

    #[test]
    fn each_package_fits_on_one_letter_page() {
        let art = Art::new(600, 400, 100.0);
        for (name, list) in PACKAGES {
            let copies = list.iter().map(|&(count, w, h)| Copies { count, w: w * 72.0, h: h * 72.0 }).collect();
            let l = package(&PageSetup::for_package(), &art, &Arrangement::Sizes(copies), 0.0, FILL, RGB).unwrap();
            assert_eq!(l.pages.len(), 1, "{name}");
            let p = &l.pages[0];
            assert_eq!(p.images.len(), list.iter().map(|c| c.0).sum::<usize>(), "{name}");
            for (i, a) in p.images.iter().enumerate() {
                assert!(p.live.contains(a.clip), "{name}");
                assert!(a.dst.contains(a.clip), "{name}: the image fills its cell");
                for b in &p.images[i + 1..] {
                    let o = a.clip.intersect(b.clip);
                    assert!(o.w < 1e-3 || o.h < 1e-3, "{name}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_grid_has_equal_cells_and_turns_the_image() {
        let art = Art::new(600, 400, 100.0);
        let grid = Arrangement::Grid { rows: 4, columns: 2 };
        let l = package(&PageSetup::default(), &art, &grid, 9.0, CellFit { fill: false, rotate: true }, RGB).unwrap();
        let p = &l.pages[0];
        assert_eq!((p.images.len(), l.grid), (8, (4, 2)));
        assert!(near(p.images[7].clip.right(), 576.0) && near(p.images[7].clip.bottom(), 756.0));
        assert_eq!(p.images[0].turns, 0, "the cell is wide, like the image");
        let grid = Arrangement::Grid { rows: 2, columns: 4 };
        let l = package(&PageSetup::default(), &art, &grid, 9.0, CellFit { fill: false, rotate: true }, RGB).unwrap();
        assert_eq!(l.pages[0].images[0].turns, 1);
        assert!(l.pages[0].images.iter().all(|i| i.clip.contains(i.dst)), "the complete image is visible");
        for bad in [Arrangement::Grid { rows: 0, columns: 1 }, Arrangement::Grid { rows: 5000, columns: 5000 }, Arrangement::Sizes(vec![])] {
            assert!(package(&PageSetup::default(), &art, &bad, 9.0, FILL, RGB).is_err());
        }
        let large = Arrangement::Sizes(vec![Copies { count: 1, w: 5000.0, h: 5000.0 }]);
        assert!(package(&PageSetup::default(), &art, &large, 0.0, FILL, RGB).unwrap_err().contains("larger"));
        let many = Arrangement::Sizes(vec![Copies { count: 7, w: 200.0, h: 300.0 }]);
        let l = package(&PageSetup::default(), &art, &many, 5.0, FILL, RGB).unwrap();
        assert_eq!(l.pages.iter().map(|p| p.images.len()).sum::<usize>(), 7);
        assert!(l.pages.len() > 1 && l.warnings.len() == 1);
    }

    #[test]
    fn a_contact_sheet_puts_each_image_and_caption_in_its_cell() {
        let items: Vec<SheetItem> =
            (0..33).map(|i| SheetItem { caption: format!("Bild {i} – übung.png"), w: 100 + i * 40, h: 300 }).collect();
        let o = ContactOptions { title: "Reise 2024".into(), ..ContactOptions::default() };
        let l = contact_sheet(&PageSetup::default(), &items, &o).unwrap();
        assert_eq!(l.pages.len(), 2);
        assert_eq!((l.pages[0].images.len(), l.pages[1].images.len()), (30, 3));
        assert_eq!(l.pages[1].images[2].image, 32);
        for p in &l.pages {
            for s in &p.shapes {
                assert!(p.sheet().contains(s.bounds().unwrap()));
            }
            for (i, a) in p.images.iter().enumerate() {
                assert!(a.clip.contains(a.dst));
                assert!(p.images[i + 1..].iter().all(|b| a.clip.intersect(b.clip).is_empty()));
            }
        }
        assert_eq!(l.pages[0].shapes.len(), 31, "one title and 30 captions");
        assert!(contact_sheet(&PageSetup::default(), &[], &o).is_err());
        let o = ContactOptions { rows: 0, ..o };
        assert!(contact_sheet(&PageSetup::default(), &items, &o).is_err());
        let o = ContactOptions { rows: 100, columns: 100, gap: 50.0, ..o };
        assert!(contact_sheet(&PageSetup::default(), &items, &o).unwrap_err().contains("too small"));
    }

    #[test]
    fn impossible_papers_and_margins_give_errors() {
        let art = Art::new(10, 10, 72.0);
        for custom in [(0.0, 100.0), (-5.0, 100.0), (f64::NAN, 100.0), (1e12, 100.0)] {
            let s = PageSetup { paper: PaperSize::Custom, custom, ..PageSetup::default() };
            assert!(single(&s, &art, RGB).is_err(), "{custom:?}");
            assert!(tiles(&s, &art, RGB).is_err(), "{custom:?}");
        }
        let s = PageSetup { margins: Edges::all(400.0), ..PageSetup::default() };
        assert!(single(&s, &art, RGB).unwrap_err().contains("margins"));
        // The largest document with the lowest resolution stays below the limit of the page size.
        let l = single(&PageSetup::for_export(), &Art::new(16384, 16384, 1.0), RGB).unwrap_err();
        assert!(l.contains("page size"), "{l}");
        assert!(single(&PageSetup::for_export(), &Art::new(16384, 16384, 2.0), RGB).is_ok());
    }

    #[test]
    fn a_border_stays_inside_the_image() {
        let art = Art::new(400, 300, 72.0);
        let s = PageSetup { border: 4.0, border_color: [9, 8, 7], ..PageSetup::default() };
        let p = single(&s, &art, RGB).unwrap().pages.remove(0);
        assert_eq!(p.shapes[0].paint, Paint::Color([9, 8, 7]));
        assert!(p.images[0].dst.contains(p.shapes[0].bounds().unwrap()));
        // On a poster only the outer pages show the border.
        let s = PageSetup { border: 4.0, corner_marks: false, labels: false, ..PageSetup::for_tiles() };
        let l = tiles(&s, &Art::new(3000, 3000, 72.0), RGB).unwrap();
        let (rows, cols) = l.grid;
        assert!(rows > 2 && cols > 2);
        assert!(l.pages[cols + 1].shapes.is_empty());
        assert_eq!(l.pages[0].shapes.len(), 2);
    }
}
