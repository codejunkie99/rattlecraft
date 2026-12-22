//! The layout: from the element tree to boxes in the window.
//!
//! The rules come from the element trees in `rune-app/src` and from the positions in
//! `docs/screenshots`. They are close to CSS flexbox with these differences:
//!
//! * A border takes no space. A child can cover the border of its parent.
//! * An element does not become smaller when its parent is too small. It overflows.
//!
//! All values are logical pixels. Only the painter rounds to device pixels.

use std::collections::HashMap;
use std::sync::Arc;

use crate::color::Color;
use crate::el::{Align, Dir, El, Handlers, Justify, Kind, Len, Style};
use crate::style::TextStyle;
use crate::text::{self, TextLayout};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect { x, y, w: (self.right().min(o.right()) - x).max(0.0), h: (self.bottom().min(o.bottom()) - y).max(0.0) }
    }
}

/// One element with its place in the window.
pub(crate) struct Item {
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub kind: Kind,
    pub style: Style,
    pub handlers: Handlers,
    pub key: Option<String>,
    pub role: Option<String>,
    pub help: Option<String>,
    /// The key, or the path from the nearest ancestor with a key. It is the same in the next
    /// frame, so the runtime uses it for the scroll position, the focus and the pressed state.
    pub id: String,
    /// The color and the font of the element or of the nearest ancestor that sets them.
    pub color: Color,
    pub font: TextStyle,
    pub rect: Rect,
    pub text: Option<Arc<TextLayout>>,
    /// The height of the content of a scroll area, with its padding.
    pub content_height: f32,
    pub scroll: f32,
}

/// All elements in the order of painting. A parent is always before its children.
pub(crate) struct Tree {
    pub items: Vec<Item>,
}

impl Tree {
    pub fn new(root: El, size: (f32, f32), scroll: &mut HashMap<String, f32>) -> Self {
        let mut items = Vec::new();
        flatten(root, None, &mut items);
        let mut engine = Engine { memo: vec![Vec::new(); items.len()], items: &mut items, scroll };
        let known = |len: Len, window: f32| match len {
            Len::Px(v) => Some(v),
            Len::Full => Some(window),
            Len::Auto => None,
        };
        let style = &engine.items[0].style;
        let limits = Limits { w: known(style.width, size.0), h: known(style.height, size.1), room: size.0 };
        let [w, h] = engine.measure(0, limits);
        engine.place(0, Rect { x: 0.0, y: 0.0, w, h });
        Self { items }
    }

    pub fn empty() -> Self {
        Self { items: Vec::new() }
    }

    pub fn by_key(&self, key: &str) -> Option<usize> {
        self.items.iter().position(|i| i.key.as_deref() == Some(key))
    }

    pub fn by_id(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    /// The element and its ancestors, from the inside to the outside.
    pub fn chain(&self, start: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(start), |&i| self.items[i].parent)
    }

    /// True if the element or an ancestor ignores the pointer.
    pub fn is_inert(&self, index: usize) -> bool {
        self.chain(index).any(|i| self.items[i].style.inert)
    }

    /// The part of the window in which the element can be visible.
    pub fn clip_of(&self, index: usize) -> Option<Rect> {
        self.chain(index).skip(1).filter(|&i| self.items[i].clips()).map(|i| self.items[i].rect).reduce(|a, b| a.intersect(&b))
    }

    /// The topmost element at a position that is a target for the pointer.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.items.len()).rev().find(|&i| {
            let item = &self.items[i];
            item.is_target() && item.rect.contains(x, y) && !self.is_inert(i) && self.clip_of(i).is_none_or(|c| c.contains(x, y))
        })
    }
}

impl Item {
    pub fn is_target(&self) -> bool {
        self.style.hit || self.is_interactive()
    }

    pub fn is_interactive(&self) -> bool {
        self.handlers.press.is_some() || self.handlers.drag.is_some() || self.handlers.edit.is_some()
    }

    pub fn clips(&self) -> bool {
        self.style.clip.is_some() || self.style.scroll.is_some()
    }

    pub fn max_scroll(&self) -> f32 {
        if self.style.scroll.is_some() { (self.content_height - self.rect.h).max(0.0) } else { 0.0 }
    }
}

fn flatten(el: El, parent: Option<usize>, items: &mut Vec<Item>) -> usize {
    let node = *el.0;
    let index = items.len();
    let (color, font, id) = match parent {
        Some(p) => {
            let up = &items[p];
            (up.color, up.font, format!("{}/{}", up.id, up.children.len()))
        }
        None => (Color::BLACK, TextStyle::default(), "root".to_string()),
    };
    items.push(Item {
        parent,
        children: Vec::with_capacity(node.children.len()),
        color: node.style.color.unwrap_or(color),
        font: node.style.font.unwrap_or(font),
        id: node.key.clone().unwrap_or(id),
        kind: node.kind,
        style: node.style,
        handlers: node.handlers,
        key: node.key,
        role: node.role,
        help: node.help,
        rect: Rect::default(),
        text: None,
        content_height: 0.0,
        scroll: 0.0,
    });
    for child in node.children {
        let c = flatten(child, Some(index), items);
        items[index].children.push(c);
    }
    index
}

/// What the parent knows about the size of an element.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits {
    w: Option<f32>,
    h: Option<f32>,
    /// The space for the lines of a text if the width is not known.
    room: f32,
}

/// The children of an element with their boxes relative to the element.
struct Flow {
    size: [f32; 2],
    boxes: Vec<(usize, Rect)>,
    content_height: f32,
}

struct Entry {
    index: usize,
    /// Margins in the order top, right, bottom, left.
    margin: [f32; 4],
    size: [f32; 2],
    known: [Option<f32>; 2],
    grow: f32,
}

struct Engine<'a> {
    items: &'a mut Vec<Item>,
    memo: Vec<Vec<(Limits, [f32; 2])>>,
    scroll: &'a mut HashMap<String, f32>,
}

fn resolve(len: Len, parent: Option<f32>, margin: f32) -> Option<f32> {
    match len {
        Len::Px(v) => Some(v),
        Len::Full => parent.map(|p| (p - margin).max(0.0)),
        Len::Auto => None,
    }
}

impl Engine<'_> {
    fn measure(&mut self, index: usize, limits: Limits) -> [f32; 2] {
        if let Some((_, size)) = self.memo[index].iter().find(|(l, _)| *l == limits) {
            return *size;
        }
        let item = &self.items[index];
        let mut size = match &item.kind {
            Kind::Text(content) => {
                let wrap = item.style.text_wrap.then(|| limits.w.unwrap_or(limits.room));
                let layout = text::layout(content, item.font, wrap);
                [limits.w.unwrap_or(layout.width), limits.h.unwrap_or(layout.height)]
            }
            Kind::Icon(_, side) => [limits.w.unwrap_or(*side), limits.h.unwrap_or(*side)],
            Kind::Canvas(_) => [limits.w.unwrap_or(0.0), limits.h.unwrap_or(0.0)],
            Kind::Box => self.flow(index, limits).size,
        };
        if let Some(max) = self.items[index].style.max_height {
            size[1] = size[1].min(max);
        }
        self.memo[index].push((limits, size));
        size
    }

    /// Calculates the boxes of the children. This function does not change the items.
    fn flow(&mut self, index: usize, limits: Limits) -> Flow {
        let style = &self.items[index].style;
        let (dir, gap, padding, align, justify, wraps) =
            (style.dir, style.gap, style.padding, style.align, style.justify, style.flex_wrap || style.text_wrap);
        let scrolls = style.scroll.is_some();
        let main = if dir == Dir::Row { 0 } else { 1 };
        let cross = 1 - main;
        let start = [padding[3], padding[0]];
        let around = [padding[1] + padding[3], padding[0] + padding[2]];
        let inner = [limits.w.map(|w| (w - around[0]).max(0.0)), limits.h.map(|h| (h - around[1]).max(0.0))];
        // The content of a column can be higher than its scroll area, so its height is not known. In a
        // row, the content gets the height of the area. Then it cannot scroll, as in Rune.
        let definite = [inner[0], if scrolls && dir == Dir::Col { None } else { inner[1] }];
        let room = (limits.w.unwrap_or(limits.room) - around[0]).max(0.0);

        let (flowing, absolute): (Vec<usize>, Vec<usize>) =
            self.items[index].children.clone().into_iter().partition(|&c| self.items[c].style.absolute.is_none());

        let mut entries: Vec<Entry> = Vec::with_capacity(flowing.len());
        for child in flowing {
            let s = &self.items[child].style;
            let margin = s.margin;
            let sums = [margin[1] + margin[3], margin[0] + margin[2]];
            let mut known = [resolve(s.width, definite[0], sums[0]), resolve(s.height, definite[1], sums[1])];
            let stretches = align == Align::Stretch && matches!(self.items[child].kind, Kind::Box);
            if known[cross].is_none() && stretches && !wraps {
                known[cross] = definite[cross].map(|v| (v - sums[cross]).max(0.0));
            }
            let grow = s.grow;
            let size = self.measure(child, Limits { w: known[0], h: known[1], room: (room - sums[0]).max(0.0) });
            entries.push(Entry { index: child, margin, size, known, grow });
        }

        let outer = |e: &Entry, axis: usize| e.size[axis] + if axis == 0 { e.margin[1] + e.margin[3] } else { e.margin[0] + e.margin[2] };

        // Lines of entries.
        let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
        let limit = if wraps { definite[main].or((main == 0).then_some(room)) } else { None };
        let mut first = 0;
        let mut used = 0.0;
        for (i, e) in entries.iter().enumerate() {
            let size = outer(e, main);
            if i > first && limit.is_some_and(|l| used + gap + size > l + 0.01) {
                lines.push(first..i);
                first = i;
                used = size;
            } else {
                used += size + if i > first { gap } else { 0.0 };
            }
        }
        if first < entries.len() {
            lines.push(first..entries.len());
        }

        // Growing entries share the space that the other entries of their line leave. Their
        // content has no influence, so a long list in a growing scroll area stays in its panel.
        for line in &lines {
            let Some(total) = definite[main] else { continue };
            let factors: f32 = entries[line.clone()].iter().map(|e| e.grow).sum();
            if factors > 0.0 {
                let fixed: f32 = entries[line.clone()].iter().map(|e| outer(e, main) - if e.grow > 0.0 { e.size[main] } else { 0.0 }).sum();
                let free = (total - fixed - gap * (line.len() - 1) as f32).max(0.0);
                for e in &mut entries[line.clone()] {
                    if e.grow > 0.0 {
                        let size = free * e.grow / factors.max(1.0);
                        e.known[main] = Some(size);
                        let again = self.measure(e.index, Limits { w: e.known[0], h: e.known[1], room: size.min(room) });
                        e.size[cross] = again[cross];
                        e.size[main] = size;
                    }
                }
            }
        }

        let line_sizes: Vec<[f32; 2]> = lines
            .iter()
            .map(|line| {
                let along = entries[line.clone()].iter().map(|e| outer(e, main)).sum::<f32>() + gap * (line.len() - 1) as f32;
                let across = entries[line.clone()].iter().map(|e| outer(e, cross)).fold(0.0, f32::max);
                [along, across]
            })
            .collect();
        let mut content = [0.0f32; 2];
        content[main] = line_sizes.iter().map(|l| l[0]).fold(0.0, f32::max);
        content[cross] = line_sizes.iter().map(|l| l[1]).sum::<f32>() + gap * lines.len().saturating_sub(1) as f32;
        let size = [limits.w.unwrap_or(content[0] + around[0]), limits.h.unwrap_or(content[1] + around[1])];

        let mut boxes = Vec::with_capacity(entries.len() + absolute.len());
        let mut line_start = start[cross];
        for (line, [along, across]) in lines.iter().zip(&line_sizes) {
            let across = if lines.len() == 1 { definite[cross].unwrap_or(*across).max(0.0) } else { *across };
            let free = (size[main] - around[main] - along).max(0.0);
            let free = if main == 1 && scrolls { 0.0 } else { free };
            let (mut at, extra) = match justify {
                Justify::Start => (0.0, 0.0),
                Justify::Center => ((size[main] - around[main] - along) * 0.5, 0.0),
                Justify::End => (size[main] - around[main] - along, 0.0),
                Justify::Between => (0.0, if line.len() > 1 { free / (line.len() - 1) as f32 } else { 0.0 }),
            };
            at += start[main];
            for e in &mut entries[line.clone()] {
                let (before, after) = if cross == 0 { (e.margin[3], e.margin[1]) } else { (e.margin[0], e.margin[2]) };
                let stretches = align == Align::Stretch && matches!(self.items[e.index].kind, Kind::Box);
                let auto = if cross == 0 { self.items[e.index].style.width } else { self.items[e.index].style.height } == Len::Auto;
                if stretches && auto && e.known[cross].is_none() {
                    e.size[cross] = (across - before - after).max(e.size[cross]);
                }
                let space = across - before - after - e.size[cross];
                let offset = match align {
                    Align::Stretch => before,
                    Align::Center => before + space * 0.5,
                    Align::End => before + space,
                };
                let lead = if main == 0 { e.margin[3] } else { e.margin[0] };
                let mut origin = [0.0f32; 2];
                origin[main] = at + lead;
                origin[cross] = line_start + offset;
                boxes.push((e.index, Rect { x: origin[0], y: origin[1], w: e.size[0], h: e.size[1] }));
                at += outer(e, main) + gap + extra;
            }
            line_start += across + gap;
        }

        for child in absolute {
            let s = &self.items[child].style;
            let [x, y] = s.absolute.unwrap_or_default();
            let known = [resolve(s.width, Some(size[0]), 0.0), resolve(s.height, Some(size[1]), 0.0)];
            let [w, h] = self.measure(child, Limits { w: known[0], h: known[1], room: (size[0] - x).max(0.0) });
            boxes.push((child, Rect { x, y, w, h }));
        }
        Flow { size, boxes, content_height: content[1] + around[1] }
    }

    fn place(&mut self, index: usize, rect: Rect) {
        self.items[index].rect = rect;
        let item = &self.items[index];
        match &item.kind {
            Kind::Text(content) => {
                let layout = text::layout(content, item.font, item.style.text_wrap.then_some(rect.w));
                self.items[index].text = Some(layout);
            }
            Kind::Icon(..) | Kind::Canvas(_) => {}
            Kind::Box => {
                let flow = self.flow(index, Limits { w: Some(rect.w), h: Some(rect.h), room: rect.w });
                let mut offset = 0.0;
                if let Some(spec) = item_scroll(&self.items[index]) {
                    let max = (flow.content_height - rect.h).max(0.0);
                    let id = self.items[index].id.clone();
                    let start = if spec.stick_bottom { max } else { 0.0 };
                    offset = self.scroll.get(&id).copied().unwrap_or(start).clamp(0.0, max);
                    if self.scroll.contains_key(&id) {
                        // The content can become shorter while the area is scrolled.
                        self.scroll.insert(id, offset);
                    }
                    self.items[index].content_height = flow.content_height;
                    self.items[index].scroll = offset;
                }
                for (child, b) in flow.boxes {
                    self.place(child, Rect { x: rect.x + b.x, y: rect.y + b.y - offset, w: b.w, h: b.h });
                }
            }
        }
    }
}

fn item_scroll(item: &Item) -> Option<crate::style::ScrollSpec> {
    item.style.scroll
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::el::{col, el, row, text};
    use crate::style::ScrollSpec;

    fn lay(root: El) -> Tree {
        Tree::new(root, (400.0, 300.0), &mut HashMap::new())
    }

    fn rect(tree: &Tree, key: &str) -> [f32; 4] {
        let r = tree.items[tree.by_key(key).unwrap_or_else(|| panic!("no element `{key}`"))].rect;
        [r.x, r.y, r.w, r.h]
    }

    #[test]
    fn a_row_has_gaps_padding_and_centered_children() {
        let t = lay(row()
            .w(200.0)
            .h(40.0)
            .px(10.0)
            .gap(6.0)
            .items_center()
            .child(el().key("a").size(20.0, 10.0))
            .child(el().key("b").size(30.0, 20.0).mr(4.0))
            .child(el().key("c").size(5.0, 40.0)));
        assert_eq!(rect(&t, "a"), [10.0, 15.0, 20.0, 10.0]);
        assert_eq!(rect(&t, "b"), [36.0, 10.0, 30.0, 20.0]);
        assert_eq!(rect(&t, "c"), [76.0, 0.0, 5.0, 40.0]);
    }

    #[test]
    fn growing_children_share_the_free_space() {
        let t = lay(col().w(100.0).h(200.0).gap(10.0).child(el().key("a").h(20.0)).child(el().key("b").grow(1.0)).child(el().key("c").grow(3.0)));
        assert_eq!(rect(&t, "a"), [0.0, 0.0, 100.0, 20.0]);
        assert_eq!(rect(&t, "b"), [0.0, 30.0, 100.0, 40.0]);
        assert_eq!(rect(&t, "c"), [0.0, 80.0, 100.0, 120.0]);
    }

    #[test]
    fn a_long_list_in_growing_panels_stays_in_the_window() {
        let list = el().key("list").w_full().grow(1.0).scroll(ScrollSpec { stick_bottom: false }).child(el().h(900.0));
        let panel = col().key("panel").w_full().grow(1.0).child(list).child(el().key("footer").h(20.0));
        let t = lay(col().w_full().h_full().child(panel).child(el().key("status").h(30.0)));
        assert_eq!(rect(&t, "list"), [0.0, 0.0, 400.0, 250.0]);
        assert_eq!(rect(&t, "footer"), [0.0, 250.0, 400.0, 20.0]);
        assert_eq!(rect(&t, "status"), [0.0, 270.0, 400.0, 30.0]);
    }

    #[test]
    fn justify_places_the_children_along_the_main_axis() {
        let build = |r: El| lay(r.w(100.0).h(10.0).child(el().key("a").w(20.0)).child(el().key("b").w(30.0)));
        assert_eq!(rect(&build(row().justify_between()), "b")[0], 70.0);
        assert_eq!(rect(&build(row().justify_end()), "a")[0], 50.0);
        assert_eq!(rect(&build(row().center()), "a")[0], 25.0);
        // One child stays at the start.
        let one = lay(row().w(100.0).justify_between().child(el().key("a").size(20.0, 5.0)));
        assert_eq!(rect(&one, "a")[0], 0.0);
    }

    #[test]
    fn a_wrapping_row_starts_a_new_line() {
        let mut r = row().key("row").w(100.0).flex_wrap().gap(5.0);
        for i in 0..5 {
            r = r.child(el().key(format!("s{i}")).size(30.0, 12.0));
        }
        let t = lay(col().child(r));
        assert_eq!(rect(&t, "s2"), [70.0, 0.0, 30.0, 12.0]);
        assert_eq!(rect(&t, "s3"), [0.0, 17.0, 30.0, 12.0]);
        assert_eq!(rect(&t, "row"), [0.0, 0.0, 100.0, 29.0]);
    }

    #[test]
    fn absolute_children_do_not_change_the_flow_and_use_the_complete_parent() {
        let t =
            lay(el().w(80.0).h(50.0).padding(10.0).child(el().key("over").w_full().h_full().absolute(3.0, 4.0)).child(el().key("in").size(5.0, 5.0)));
        assert_eq!(rect(&t, "over"), [3.0, 4.0, 80.0, 50.0]);
        assert_eq!(rect(&t, "in"), [10.0, 10.0, 5.0, 5.0]);
    }

    #[test]
    fn an_element_overflows_instead_of_becoming_smaller() {
        let t = lay(row().w(60.0).child(el().key("a").size(50.0, 5.0)).child(el().key("b").size(50.0, 5.0)));
        assert_eq!(rect(&t, "b"), [50.0, 0.0, 50.0, 5.0]);
    }

    #[test]
    fn a_scroll_area_moves_its_content_and_keeps_the_offset_in_the_range() {
        let build = || {
            col()
                .key("area")
                .w(50.0)
                .h(100.0)
                .padding(5.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(el().key("content").w_full().h(300.0).child(el().key("item").size(10.0, 10.0)))
        };
        let mut offsets = HashMap::from([("area".to_string(), 1000.0)]);
        let t = Tree::new(build(), (400.0, 300.0), &mut offsets);
        // The content has 300 + 10 pixels and the area has 100 pixels.
        assert_eq!(offsets["area"], 210.0);
        assert_eq!(rect(&t, "item"), [5.0, -205.0, 10.0, 10.0]);
        assert_eq!(t.items[t.by_key("area").unwrap()].max_scroll(), 210.0);
    }

    #[test]
    fn a_plain_box_cannot_scroll_because_its_content_gets_its_height() {
        let content = || col().key("content").w(50.0).child(el().key("item").size(10.0, 300.0));
        let area = |a: El| a.key("area").size(50.0, 100.0).scroll(ScrollSpec { stick_bottom: false }).child(content());
        let t = lay(area(el()));
        assert_eq!(rect(&t, "content"), [0.0, 0.0, 50.0, 100.0]);
        assert_eq!(t.items[t.by_key("area").unwrap()].max_scroll(), 0.0);
        let t = lay(area(col()));
        assert_eq!(t.items[t.by_key("area").unwrap()].max_scroll(), 200.0);
    }

    #[test]
    fn the_height_limit_applies_to_the_content() {
        let t = lay(col().child(el().key("menu").w(50.0).max_h(80.0).child(el().h(200.0))));
        assert_eq!(rect(&t, "menu")[3], 80.0);
    }

    #[test]
    fn a_text_gets_the_font_of_its_ancestor() {
        let t = lay(row().font(TextStyle::new(20.0, 600.0)).child(text("abc").key("t")));
        let item = &t.items[t.by_key("t").unwrap()];
        assert_eq!(item.font.size, 20.0);
        assert!(item.rect.w > 20.0);
    }

    #[test]
    fn hits_respect_clips_inert_elements_and_the_paint_order() {
        let t = lay(el()
            .w_full()
            .h_full()
            .key("root")
            .hit()
            .child(el().key("low").absolute(0.0, 0.0).size(100.0, 100.0).hit())
            .child(el().key("cover").absolute(0.0, 0.0).size(100.0, 100.0).inert().child(el().size(100.0, 100.0).hit()))
            .child(el().absolute(200.0, 0.0).size(20.0, 20.0).clip_rounded(0.0).child(el().key("cut").size(80.0, 20.0).hit())));
        let hit = |x, y| t.hit(x, y).and_then(|i| t.items[i].key.clone());
        assert_eq!(hit(50.0, 50.0).as_deref(), Some("low"));
        assert_eq!(hit(210.0, 10.0).as_deref(), Some("cut"));
        assert_eq!(hit(230.0, 10.0).as_deref(), Some("root"));
    }
}
