//! Printing marks: crop marks, registration targets, color bars, labels and descriptions.
//!
//! All marks are vector shapes in the area outside the trim box and the bleed.

use super::setup::PageSetup;
use super::shape::{Edges, Paint, Rect, Shape, circle, fit_text, line, rect_outline, text_outline, wrap_text};
use crate::studio5::outline::Outline;

/// Length of a crop mark, and the width of the band that holds all marks.
pub const BAND: f64 = 18.0;
const HAIRLINE: f64 = 0.25;
const TARGET_RADIUS: f64 = 5.0;
const PATCH: f64 = 12.0;
const LABEL_SIZE: f64 = 8.0;
const DESCRIPTION_SIZE: f64 = 7.0;
const DESCRIPTION_LINE: f64 = 9.0;
/// Free space between the outer end of the marks and the edge of a sheet that grows for them.
const EDGE: f64 = 3.0;

/// The kind of output. It decides which patches the color bars have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bars {
    Rgb,
    Cmyk,
    Gray,
    /// A page that shows one ink.
    Plate,
}

/// The texts of one page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    /// The label above the image, for example the file name and the ink.
    pub label: String,
    /// The description below the image.
    pub description: String,
}

pub struct Marks<'a> {
    pub setup: &'a PageSetup,
    pub text: &'a PageText,
    pub bars: Bars,
}

impl Marks<'_> {
    /// Distance from the trim box to the start of the marks.
    fn start(&self) -> f64 {
        self.setup.bleed + self.setup.mark_offset
    }

    /// The part of the top and bottom band that a text can use. The middle belongs to the
    /// center marks.
    fn text_width(&self, trim_w: f64) -> f64 {
        let middle = self.setup.center_marks || self.setup.registration_marks;
        if middle { trim_w / 2.0 - TARGET_RADIUS - 12.0 } else { trim_w - 8.0 }
    }

    fn description_lines(&self, trim_w: f64) -> Vec<String> {
        let width = self.text_width(trim_w);
        if !self.setup.description || width < 20.0 {
            return Vec::new();
        }
        // The same limit as in other editors. It keeps the text inside the band.
        let text: String = self.text.description.chars().take(300).collect();
        wrap_text(&text, DESCRIPTION_SIZE, width, 12)
    }

    /// The space outside the trim box that the marks need.
    pub fn extents(&self, trim_w: f64) -> Edges {
        let s = self.setup;
        if !s.has_marks() {
            return Edges::default();
        }
        let mut e = Edges::all(self.start() + BAND + EDGE);
        let lines = self.description_lines(trim_w).len() as f64;
        e.bottom = e.bottom.max(self.start() + DESCRIPTION_LINE * lines + 2.0 + EDGE);
        e
    }

    pub fn draw(&self, trim: Rect) -> Vec<Shape> {
        let s = self.setup;
        let mut out = Vec::new();
        let d = self.start();
        let (cx, cy) = trim.center();
        let mut lines = Outline::new();
        if s.corner_marks {
            corner_lines(&mut lines, trim, d, BAND);
        }
        // The arm of a registration target lies on the center mark, so both can be on.
        let mid = d + BAND / 2.0;
        let centers = [(cx, trim.y - mid), (cx, trim.bottom() + mid), (trim.x - mid, cy), (trim.right() + mid, cy)];
        for (i, (x, y)) in centers.into_iter().enumerate() {
            let arm = BAND / 2.0;
            let vertical = i < 2;
            if s.center_marks || s.registration_marks {
                if vertical {
                    line(&mut lines, x, y - arm, x, y + arm);
                } else {
                    line(&mut lines, x - arm, y, x + arm, y);
                }
            }
            if s.registration_marks {
                if vertical {
                    line(&mut lines, x - arm, y, x + arm, y);
                } else {
                    line(&mut lines, x, y - arm, x, y + arm);
                }
                circle(&mut lines, x, y, TARGET_RADIUS);
            }
        }
        if !lines.is_empty() {
            out.push(Shape::stroke(lines, Paint::Registration(1.0), HAIRLINE));
        }
        if s.color_bars {
            self.color_bars(trim, mid, &mut out);
        }
        let width = self.text_width(trim.w);
        if s.labels && width >= 20.0 {
            let label = fit_text(&self.text.label, LABEL_SIZE, width);
            let o = text_outline(&label, LABEL_SIZE, trim.x + 4.0, trim.y - d - 5.0);
            if !o.is_empty() {
                out.push(Shape::fill(o, Paint::Registration(1.0)));
            }
        }
        let mut text = Outline::new();
        for (i, l) in self.description_lines(trim.w).iter().enumerate() {
            let y = trim.bottom() + d + DESCRIPTION_SIZE + DESCRIPTION_LINE * i as f64;
            text.append(&text_outline(l, DESCRIPTION_SIZE, trim.x + 4.0, y));
        }
        if !text.is_empty() {
            out.push(Shape::fill(text, Paint::Registration(1.0)));
        }
        out
    }

    /// A tint scale on the left side and color patches on the right side, above the center.
    fn color_bars(&self, trim: Rect, mid: f64, out: &mut Vec<Shape>) {
        let room = trim.h / 2.0 - BAND / 2.0 - 8.0;
        let steps = 11;
        let tints: Vec<Paint> = (0..steps)
            .map(|i| {
                let t = i as f64 / (steps - 1) as f64;
                match self.bars {
                    Bars::Plate => Paint::Registration(t),
                    Bars::Cmyk => Paint::Process([0.0, 0.0, 0.0, t]),
                    Bars::Rgb | Bars::Gray => Paint::Color([(255.0 * (1.0 - t)).round() as u8; 3]),
                }
            })
            .collect();
        let patches: Vec<Paint> = match self.bars {
            Bars::Plate | Bars::Cmyk => [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 1.0, 0.0],
                [1.0, 0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0, 0.0],
                [1.0, 1.0, 1.0, 0.0],
                [0.5, 0.0, 0.0, 0.0],
                [0.0, 0.5, 0.0, 0.0],
                [0.0, 0.0, 0.5, 0.0],
            ]
            .map(Paint::Process)
            .to_vec(),
            Bars::Rgb => [
                [0, 255, 255],
                [255, 0, 255],
                [255, 255, 0],
                [0, 0, 0],
                [255, 0, 0],
                [0, 255, 0],
                [0, 0, 255],
                [128, 128, 128],
            ]
            .map(Paint::Color)
            .to_vec(),
            Bars::Gray => Vec::new(),
        };
        for (x, colors) in [(trim.x - mid, tints), (trim.right() + mid, patches)] {
            if colors.is_empty() {
                continue;
            }
            let size = PATCH.min(room / colors.len() as f64);
            if size < 1.0 {
                continue;
            }
            let bar = Rect::new(x - size / 2.0, trim.y + 4.0, size, size * colors.len() as f64);
            for (i, paint) in colors.into_iter().enumerate() {
                let r = Rect::new(bar.x, bar.y + size * i as f64, size, size);
                out.push(Shape::fill(rect_outline(r), paint));
            }
            // The frame makes the white step visible.
            out.push(Shape::stroke(rect_outline(bar), Paint::Registration(1.0), HAIRLINE));
        }
    }
}

/// Adds two lines at each corner of `r`. They start at the distance `gap` from the corner.
pub fn corner_lines(o: &mut Outline, r: Rect, gap: f64, length: f64) {
    for [x0, y0, x1, y1] in corner_segments(r, gap, length) {
        line(o, x0, y0, x1, y1);
    }
}

fn corner_segments(r: Rect, gap: f64, length: f64) -> [[f64; 4]; 8] {
    let far = gap + length;
    let (l, t, rt, b) = (r.x, r.y, r.right(), r.bottom());
    [
        [l - far, t, l - gap, t],
        [l, t - far, l, t - gap],
        [rt + gap, t, rt + far, t],
        [rt, t - far, rt, t - gap],
        [l - far, b, l - gap, b],
        [l, b + gap, l, b + far],
        [rt + gap, b, rt + far, b],
        [rt, b + gap, rt, b + far],
    ]
}

/// Cut marks for several images on one sheet. A mark that would touch another image is
/// left out, because the mark of the neighbor or the free area shows the same cut line.
pub fn cell_marks(cells: &[Rect], gap: f64, sheet: Rect) -> Option<Shape> {
    let mut o = Outline::new();
    for (i, cell) in cells.iter().enumerate() {
        for seg in corner_segments(*cell, gap, BAND / 2.0) {
            let [x0, y0, x1, y1] = seg;
            let around = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()).grow(HAIRLINE);
            let free = cells.iter().enumerate().all(|(j, c)| i == j || around.intersect(*c).is_empty());
            if free && sheet.contains(around) {
                line(&mut o, x0, y0, x1, y1);
            }
        }
    }
    (!o.is_empty()).then(|| Shape::stroke(o, Paint::Registration(1.0), HAIRLINE))
}

/// Short lines in the margin that show where the neighbor tiles start and end.
/// `xs` and `ys` are positions on the page.
pub fn overlap_ticks(trim: Rect, xs: &[f64], ys: &[f64], gap: f64) -> Option<Shape> {
    let mut o = Outline::new();
    let len = BAND / 2.0;
    for &x in xs {
        line(&mut o, x, trim.y - gap - len, x, trim.y - gap);
        line(&mut o, x, trim.bottom() + gap, x, trim.bottom() + gap + len);
    }
    for &y in ys {
        line(&mut o, trim.x - gap - len, y, trim.x - gap, y);
        line(&mut o, trim.right() + gap, y, trim.right() + gap + len, y);
    }
    (!o.is_empty()).then(|| Shape::stroke(o, Paint::Registration(0.5), HAIRLINE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_marks() -> PageSetup {
        PageSetup {
            registration_marks: true,
            corner_marks: true,
            center_marks: true,
            color_bars: true,
            labels: true,
            description: true,
            bleed: 9.0,
            ..PageSetup::default()
        }
    }

    #[test]
    fn all_marks_stay_between_the_bleed_and_the_extents() {
        let setup = all_marks();
        let text = PageText { label: "Poster — Cyan".into(), description: "A long description. ".repeat(20) };
        for bars in [Bars::Rgb, Bars::Cmyk, Bars::Gray, Bars::Plate] {
            for (w, h) in [(600.0, 400.0), (240.0, 150.0), (60.0, 40.0), (2000.0, 90.0)] {
                let m = Marks { setup: &setup, text: &text, bars };
                let trim = Rect::new(100.0, 100.0, w, h);
                let bleed = trim.grow(setup.bleed);
                let outer = trim.outset(m.extents(w));
                let shapes = m.draw(trim);
                assert!(!shapes.is_empty());
                for s in &shapes {
                    let b = s.bounds().unwrap();
                    assert!(outer.contains(b), "{bars:?} {w}x{h}: {b:?} is outside {outer:?}");
                    // Each contour stays outside the bleed. The box of a complete shape does not.
                    for (points, _) in s.outline.polylines() {
                        for (x, y) in points {
                            let p = Rect::new(x as f64, y as f64, 0.0, 0.0);
                            assert!(!bleed.inset(Edges::all(0.01)).contains(p), "{bars:?} {w}x{h}: {p:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn crop_marks_point_at_the_corners() {
        let setup = PageSetup { corner_marks: true, ..PageSetup::default() };
        let m = Marks { setup: &setup, text: &PageText::default(), bars: Bars::Rgb };
        let shapes = m.draw(Rect::new(50.0, 60.0, 200.0, 100.0));
        assert_eq!(shapes.len(), 1);
        let lines = shapes[0].outline.polylines();
        assert_eq!(lines.len(), 8);
        let d = setup.mark_offset as f32;
        assert!(lines.contains(&(vec![(50.0 - d - 18.0, 60.0), (50.0 - d, 60.0)], false)));
        assert!(lines.contains(&(vec![(250.0, 160.0 + d), (250.0, 160.0 + d + 18.0)], false)));
        assert!(Marks { setup: &PageSetup::default(), ..m }.draw(Rect::new(0.0, 0.0, 9.0, 9.0)).is_empty());
    }

    #[test]
    fn the_bars_of_a_plate_use_registration_tints() {
        let setup = PageSetup { color_bars: true, ..PageSetup::default() };
        let text = PageText::default();
        let paints = |bars| -> Vec<Paint> {
            Marks { setup: &setup, text: &text, bars }.draw(Rect::new(0.0, 0.0, 400.0, 400.0)).iter().map(|s| s.paint).collect()
        };
        assert!(paints(Bars::Plate).contains(&Paint::Registration(0.5)));
        assert!(paints(Bars::Cmyk).contains(&Paint::Process([0.0, 0.0, 0.0, 0.5])));
        assert!(paints(Bars::Rgb).contains(&Paint::Color([255, 0, 0])));
        assert!(!paints(Bars::Gray).contains(&Paint::Color([255, 0, 0])));
    }

    #[test]
    fn cut_marks_do_not_touch_a_neighbor_image() {
        let sheet = Rect::new(0.0, 0.0, 500.0, 500.0);
        let cells = [Rect::new(100.0, 100.0, 100.0, 100.0), Rect::new(200.0, 100.0, 100.0, 100.0)];
        let o = cell_marks(&cells, 2.0, sheet).unwrap().outline;
        for (points, _) in o.polylines() {
            for (x, y) in points {
                for c in cells {
                    assert!(!c.contains(Rect::new(x as f64, y as f64, 0.0, 0.0)), "{x} {y}");
                }
            }
        }
        // The horizontal marks between the two images are missing.
        assert_eq!(o.polylines().len(), 12);
        assert!(cell_marks(&[sheet], 2.0, sheet).is_none(), "no space for marks");
    }
}
