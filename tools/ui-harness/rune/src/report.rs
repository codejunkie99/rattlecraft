//! The layout report: problems that a person sees on the screen, found with numbers.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde_json::{Value, json};

use crate::color::contrast;
use crate::dump;
use crate::el::{Dir, Kind};
use crate::layout::{Rect, Tree};
use crate::paint::device_area;
use crate::raster::Surface;
use crate::runtime::Runtime;

/// Differences up to this size, in logical pixels, are not visible.
const TOLERANCE: f32 = 0.5;
/// The minimum size of a target in WCAG 2.2, criterion 2.5.8.
const MIN_TARGET: f32 = 24.0;
/// The minimum contrast of normal text in WCAG 2.2, criterion 1.4.3.
const MIN_CONTRAST: f32 = 4.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Check {
    TextFit,
    OutsideParent,
    Overlap,
    SmallTarget,
    Contrast,
    NoLabel,
    DuplicateKey,
    MissingGlyph,
}

impl Check {
    fn name(self) -> &'static str {
        match self {
            Check::TextFit => "text-fit",
            Check::OutsideParent => "outside-parent",
            Check::Overlap => "overlap",
            Check::SmallTarget => "small-target",
            Check::Contrast => "contrast",
            Check::NoLabel => "no-label",
            Check::DuplicateKey => "duplicate-key",
            Check::MissingGlyph => "missing-glyph",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Finding {
    pub scene: String,
    pub check: Check,
    pub id: String,
    pub rect: Rect,
    pub detail: String,
}

impl Finding {
    pub fn json(&self) -> Value {
        json!({
            "scene": self.scene, "check": self.check.name(), "id": self.id,
            "rect": dump::rect(&self.rect), "detail": self.detail,
        })
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let r = &self.rect;
        write!(f, "{:<14} {:<14} {} at {:.0},{:.0} size {:.1}x{:.1}: {}", self.scene, self.check.name(), self.id, r.x, r.y, r.w, r.h, self.detail)
    }
}

/// The number of findings for each check.
pub(crate) fn summary(findings: &[Finding]) -> String {
    let mut counts: BTreeMap<Check, usize> = BTreeMap::new();
    for f in findings {
        *counts.entry(f.check).or_default() += 1;
    }
    let parts: Vec<String> = counts.iter().map(|(c, n)| format!("{} {n}", c.name())).collect();
    if parts.is_empty() { "no findings".into() } else { format!("{} findings: {}", findings.len(), parts.join(", ")) }
}

pub(crate) fn check<S: 'static>(scene: &str, rt: &Runtime<S>) -> Vec<Finding> {
    // The picture without text has the background of each text.
    check_tree(scene, &rt.core.tree, &rt.draw(false), rt.core.env.scale)
}

fn is_inside(inner: &Rect, outer: &Rect, vertical: bool) -> bool {
    inner.x >= outer.x - TOLERANCE
        && inner.right() <= outer.right() + TOLERANCE
        && (!vertical || (inner.y >= outer.y - TOLERANCE && inner.bottom() <= outer.bottom() + TOLERANCE))
}

/// The text of an element and its descendants.
fn label(tree: &Tree, index: usize) -> String {
    let item = &tree.items[index];
    let mut out = match &item.kind {
        Kind::Text(t) => t.clone(),
        _ => item.help.clone().unwrap_or_default(),
    };
    for &c in &item.children {
        out.push_str(&label(tree, c));
    }
    out
}

/// The box around an element and the children that it does not clip.
fn extent(tree: &Tree, index: usize) -> Rect {
    let item = &tree.items[index];
    let mut out = item.rect;
    if !item.clips() {
        for &c in item.children.iter().filter(|&&c| tree.items[c].style.absolute.is_none()) {
            let e = extent(tree, c);
            let (x, y) = (out.x.min(e.x), out.y.min(e.y));
            out = Rect { x, y, w: out.right().max(e.right()) - x, h: out.bottom().max(e.bottom()) - y };
        }
    }
    out
}

/// The lowest contrast of a color in an area of the picture. One percent of the pixels can be
/// lower, so a thin line behind the text has no influence.
fn lowest_contrast(surface: &Surface, rect: &Rect, scale: f32, color: [f32; 4]) -> Option<f32> {
    let area = device_area(rect, scale, surface);
    let mut ratios = Vec::new();
    for y in area.y0..area.y1 {
        for x in area.x0..area.x1 {
            let below = surface.pixel(x as usize, y as usize).map(|v| v as f32 / 255.0);
            let ink = std::array::from_fn(|i| color[i] * color[3] + below[i] * (1.0 - color[3]));
            ratios.push(contrast(ink, below));
        }
    }
    if ratios.is_empty() {
        return None;
    }
    let index = ratios.len() / 100;
    Some(*ratios.select_nth_unstable_by(index, f32::total_cmp).1)
}

fn check_tree(scene: &str, tree: &Tree, background: &Surface, scale: f32) -> Vec<Finding> {
    let mut out = Vec::new();
    let window = tree.items.first().map(|i| i.rect).unwrap_or_default();
    let mut keys: HashMap<&str, usize> = HashMap::new();
    let mut add = |check, index: usize, detail: String| {
        let item = &tree.items[index];
        out.push(Finding { scene: scene.into(), check, id: item.id.clone(), rect: item.rect, detail });
    };
    for (i, item) in tree.items.iter().enumerate() {
        if let Some(key) = &item.key {
            let count = keys.entry(key).or_default();
            *count += 1;
            if *count == 2 {
                add(Check::DuplicateKey, i, "an other element has the same key".into());
            }
        }
        let clip = tree.clip_of(i).unwrap_or(window).intersect(&window);
        let visible = item.rect.intersect(&clip);
        if let Some(p) = item.parent
            && item.style.absolute.is_none()
        {
            let parent = &tree.items[p];
            if !is_inside(&item.rect, &parent.rect, parent.style.scroll.is_none()) {
                let r = &parent.rect;
                add(Check::OutsideParent, i, format!("the parent {} ends at {:.1},{:.1}", parent.id, r.right(), r.bottom()));
            }
        }
        if !item.style.flex_wrap {
            let flow: Vec<usize> = item.children.iter().copied().filter(|&c| tree.items[c].style.absolute.is_none()).collect();
            for pair in flow.windows(2) {
                let both = extent(tree, pair[0]).intersect(&extent(tree, pair[1]));
                if both.w > TOLERANCE && both.h > TOLERANCE {
                    let kind = if item.style.dir == Dir::Row { "row" } else { "column" };
                    let other = &tree.items[pair[0]].id;
                    add(Check::Overlap, pair[1], format!("covers {:.1}x{:.1} of {other} in a {kind}", both.w, both.h));
                }
            }
        }
        // All other checks are only about the parts that a person can see now.
        if visible.w <= 0.0 || visible.h <= 0.0 {
            continue;
        }
        if let (Kind::Text(content), Some(layout)) = (&item.kind, &item.text) {
            if layout.width > item.rect.w + TOLERANCE || layout.height > item.rect.h + TOLERANCE {
                add(Check::TextFit, i, format!("\"{content}\" needs {:.1}x{:.1}", layout.width, layout.height));
            } else if item.rect.right() > clip.right() + TOLERANCE {
                add(Check::TextFit, i, format!("\"{content}\" is cut at x = {:.1}", clip.right()));
            }
            if !layout.missing.is_empty() {
                add(Check::MissingGlyph, i, format!("no font has {:?}", layout.missing));
            }
            if !content.trim().is_empty()
                && let Some(ratio) = lowest_contrast(background, &visible, scale, item.color.encoded())
                && ratio < MIN_CONTRAST
            {
                add(Check::Contrast, i, format!("\"{content}\" has {ratio:.2}:1"));
            }
        }
        if item.is_interactive() && !tree.is_inert(i) {
            if item.rect.w < MIN_TARGET - 0.01 || item.rect.h < MIN_TARGET - 0.01 {
                add(Check::SmallTarget, i, format!("smaller than {MIN_TARGET}x{MIN_TARGET}"));
            }
            if label(tree, i).trim().is_empty() {
                add(Check::NoLabel, i, "no text and no help".into());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::el::{El, col, el, row, text};
    use crate::runtime::Env;
    use crate::{Color, TextStyle};

    /// The ids of the findings of one check.
    fn find(check: Check, view: fn() -> El) -> Vec<String> {
        let mut rt = Runtime::new((), move |_, _| view(), (400.0, 300.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        super::check("test", &rt).into_iter().filter(|f| f.check == check).map(|f| f.id).collect()
    }

    fn grey(v: f32) -> Color {
        Color { r: v, g: v, b: v, a: 1.0 }
    }

    #[test]
    fn finds_text_that_is_too_wide_for_its_box() {
        let view = || row().w_full().h_full().child(text("a long text in a small box").key("bad").w(30.0)).child(text("short").key("good"));
        assert_eq!(find(Check::TextFit, view), ["bad"]);
    }

    #[test]
    fn finds_children_outside_their_parent_and_overlaps() {
        let view = || {
            row()
                .w_full()
                .h_full()
                .gap(4.0)
                .child(el().key("a").size(50.0, 20.0).child(el().key("wide").size(80.0, 20.0)))
                .child(el().key("b").size(50.0, 20.0))
                .child(el().key("c").size(50.0, 20.0).child(el().absolute(40.0, 0.0).size(80.0, 20.0)))
        };
        assert_eq!(find(Check::OutsideParent, view), ["wide"]);
        assert_eq!(find(Check::Overlap, view), ["b"]);
    }

    #[test]
    fn finds_small_targets_and_targets_without_a_label() {
        let view = || {
            let button = |key: &str, side: f32| row().key(key).size(side, side).hit().on_press(|_: &mut ()| {});
            col()
                .w_full()
                .h_full()
                .child(button("small", 23.0).child(text("x")))
                .child(button("silent", 24.0))
                .child(button("helped", 24.0).help("Save"))
        };
        assert_eq!(find(Check::SmallTarget, view), ["small"]);
        assert_eq!(find(Check::NoLabel, view), ["silent"]);
    }

    #[test]
    fn compares_the_text_with_the_picture_below_it() {
        let view = || {
            col()
                .w_full()
                .h_full()
                .fill(grey(0.0))
                .font(TextStyle::new(14.0, 400.0))
                .child(text("white").key("white").color(Color::WHITE))
                .child(text("dark").key("dark").color(grey(0.05)))
                .child(row().fill(Color::WHITE).child(text("on white").key("on-white").color(Color::WHITE)))
                .child(text("thin").key("thin").color(Color { a: 0.2, ..Color::WHITE }))
        };
        assert_eq!(find(Check::Contrast, view), ["dark", "on-white", "thin"]);
    }

    #[test]
    fn finds_duplicate_keys_and_missing_glyphs() {
        let view = || col().child(el().key("k")).child(el().key("k")).child(text("\u{1F600}").key("smile"));
        assert_eq!(find(Check::DuplicateKey, view), ["k"]);
        assert_eq!(find(Check::MissingGlyph, view), ["smile"]);
    }
}
