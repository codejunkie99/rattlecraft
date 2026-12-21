//! The snapping engine: smart guides, equal spacing and equal sizes.
//!
//! The UI makes one [`Scene`] when a drag starts, and calls [`Scene::snap`] for each move of
//! the pointer. The scene has the bounds of all objects, so that a call reads no pixels.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{choice, neat, number, opt_ids};
use super::geom::{BoundsMode, IRect, RectF, Tree, layer_bounds, selection_bounds};
use super::rulers::{Grid, axis_scale};
use super::units::{LengthUnit, Scale};
use super::{artboards, canvas, guides};
use crate::rt_core::doc::{Document, LayerKind};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

/// What the engine can snap to. When two targets have the same distance, the first one in
/// this order wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Guide,
    Artboard,
    Canvas,
    Selection,
    Slice,
    LayerEdge,
    LayerCenter,
    Spacing,
    Size,
    Grid,
}

/// The settings of the application for snapping.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SnapPrefs {
    pub enabled: bool,
    pub guides: bool,
    pub artboards: bool,
    pub canvas: bool,
    pub selection: bool,
    pub slices: bool,
    pub layers: bool,
    pub spacing: bool,
    pub sizes: bool,
    pub grid: bool,
    /// The largest distance for a snap in pixels of the screen.
    pub tolerance: f64,
}

impl Default for SnapPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            guides: true,
            artboards: true,
            canvas: true,
            selection: true,
            slices: true,
            layers: true,
            spacing: true,
            sizes: true,
            grid: false,
            tolerance: 8.0,
        }
    }
}

/// The sides of the rectangle that follow the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    /// -1 for the left side, 1 for the right side, 0 for no side.
    pub x: i8,
    /// -1 for the top side, 1 for the bottom side, 0 for no side.
    pub y: i8,
}

impl Handle {
    /// The complete rectangle moves.
    pub const MOVE: Self = Self { x: 0, y: 0 };
}

const HANDLES: &[&str] = &["move", "topLeft", "top", "topRight", "left", "right", "bottomLeft", "bottom", "bottomRight"];

fn handle(index: usize) -> Handle {
    let (x, y) = [(0, 0), (-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)][index.min(8)];
    Handle { x, y }
}

/// One target that the result is in line with.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub kind: Kind,
    /// `true` for a position on the horizontal axis.
    pub on_x: bool,
    pub pos: f64,
}

/// A smart guide line in document coordinates.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Line {
    pub kind: Kind,
    pub from: (f64, f64),
    pub to: (f64, f64),
}

/// A distance with its text. The UI draws a line with two ends and the text in the middle.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Label {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Snap {
    /// The distance from the requested position to the new position.
    pub dx: f64,
    pub dy: f64,
    pub rect: RectF,
    pub hits: Vec<Hit>,
    pub lines: Vec<Line>,
    pub labels: Vec<Label>,
}

/// A position on one axis.
#[derive(Clone, Copy, Debug)]
struct Target {
    pos: f64,
    kind: Kind,
    center: bool,
    /// The extent of the object on the other axis.
    span: (f64, f64),
    object: bool,
}

/// One axis of a rectangle: the start, the end, and the extent on the other axis.
#[derive(Clone, Copy, Debug)]
struct Seg {
    a: f64,
    b: f64,
    span: (f64, f64),
}

impl Seg {
    fn of(r: RectF, on_x: bool) -> Self {
        let (x, y) = ((r.x, r.right()), (r.y, r.bottom()));
        let (main, span) = if on_x { (x, y) } else { (y, x) };
        Self { a: main.0, b: main.1, span }
    }

    fn beside(&self, o: &Seg) -> bool {
        self.span.0 < o.span.1 && o.span.0 < self.span.1
    }

    fn shifted(self, d: f64) -> Self {
        Self { a: self.a + d, b: self.b + d, ..self }
    }
}

/// Everything that a moving rectangle can snap to.
pub struct Scene {
    x: Vec<Target>,
    y: Vec<Target>,
    objects: Vec<RectF>,
    prefs: SnapPrefs,
    grid: Grid,
    unit: LengthUnit,
    scale_x: Scale,
    scale_y: Scale,
}

/// Positions that differ by less than this are equal.
const SAME: f64 = 1e-6;

impl Scene {
    /// Reads all targets of the document. `moving` are the layers that move: they and their
    /// children are not targets.
    pub fn collect(session: &StudioSession, moving: &[u32]) -> Self {
        let doc = &session.doc;
        let layout = &session.v5.layout;
        let prefs = layout.prefs.snap;
        let mut s = Self::empty(doc, prefs);
        s.grid = layout.view.grid;
        s.unit = layout.view.rulers.unit;
        if prefs.canvas {
            s.add_rect(IRect::canvas(doc).into(), Kind::Canvas, true, false);
        }
        let tree = Tree::new(doc);
        let moves = |id: u32| moving.contains(&id) || tree.ancestors(id).iter().any(|a| moving.contains(a));
        let boards = artboards::live(session, doc);
        if prefs.artboards {
            for a in boards.iter().filter(|a| !moves(a.layer_id) && tree.shown(a.layer_id)) {
                s.add_rect(a.rect.into(), Kind::Artboard, true, false);
            }
        }
        if prefs.guides {
            let list = guides::current(&layout.content, doc);
            let full = |horizontal: bool| (0.0, if horizontal { doc.w } else { doc.h } as f64);
            for g in list.iter().filter(|g| !g.hidden && (g.artboard == 0 || !moves(g.artboard))) {
                let t = Target { pos: g.pos, kind: Kind::Guide, center: false, span: full(g.horizontal), object: false };
                let axis = if g.horizontal { &mut s.y } else { &mut s.x };
                axis.push(t);
            }
        }
        if let Some(b) = selection_bounds(doc).filter(|_| prefs.selection) {
            s.add_rect(b.into(), Kind::Selection, true, false);
        }
        if prefs.slices {
            // The base adds example slices to each document. They are not the work of the user.
            let example = crate::studio_pro3::default_web_slices(doc.w, doc.h);
            if !canvas::same_slices(&session.web_slices, &example) {
                for w in &session.web_slices {
                    let r = RectF { x: w.x as f64, y: w.y as f64, w: w.w as f64, h: w.h as f64 };
                    s.add_rect(r, Kind::Slice, false, false);
                }
            }
        }
        if prefs.layers || prefs.spacing || prefs.sizes {
            for l in doc.layers.iter().filter(|l| l.kind != LayerKind::Group && tree.shown(l.id) && !moves(l.id)) {
                if let Some(b) = layer_bounds(session, &tree, l.id, BoundsMode::Pixels) {
                    s.objects.push(b.into());
                    if prefs.layers {
                        s.add_rect(b.into(), Kind::LayerEdge, true, true);
                    }
                }
            }
        }
        s
    }

    fn empty(doc: &Document, prefs: SnapPrefs) -> Self {
        Self {
            x: Vec::new(),
            y: Vec::new(),
            objects: Vec::new(),
            prefs,
            grid: Grid::default(),
            unit: LengthUnit::Px,
            scale_x: axis_scale(doc, true),
            scale_y: axis_scale(doc, false),
        }
    }

    fn add_rect(&mut self, r: RectF, kind: Kind, center: bool, object: bool) {
        for (on_x, list) in [(true, &mut self.x), (false, &mut self.y)] {
            let s = Seg::of(r, on_x);
            let target = |pos, kind, center| Target { pos, kind, center, span: s.span, object };
            list.push(target(s.a, kind, false));
            list.push(target(s.b, kind, false));
            if center {
                let kind = if kind == Kind::LayerEdge { Kind::LayerCenter } else { kind };
                list.push(target((s.a + s.b) / 2.0, kind, true));
            }
        }
    }

    /// Finds the best position for a rectangle or, with a size of 0, for a point. `zoom` 1
    /// means that one pixel of the document is one pixel of the screen.
    pub fn snap(&self, rect: RectF, handle: Handle, zoom: f64) -> Snap {
        let mut out = Snap { rect, ..Snap::default() };
        if !self.prefs.enabled || !rect.is_finite() || !(zoom.is_finite() && zoom > 0.0) {
            return out;
        }
        let tolerance = self.prefs.tolerance.max(0.0) / zoom;
        let moves = handle == Handle::MOVE;
        // First the positions of both axes, then the lines, which need the final rectangle.
        let side_x = self.best(true, rect, handle.x, moves, tolerance);
        let side_y = self.best(false, rect, handle.y, moves, tolerance);
        (out.dx, out.dy) = (side_x.map_or(0.0, |b| b.0), side_y.map_or(0.0, |b| b.0));
        out.rect = apply(apply(rect, true, handle.x, moves, out.dx), false, handle.y, moves, out.dy);
        for (on_x, side, best) in [(true, handle.x, side_x), (false, handle.y, side_y)] {
            if let Some((_, kind)) = best {
                self.explain(on_x, side, moves, kind, &mut out);
            }
        }
        out
    }

    fn best(&self, on_x: bool, rect: RectF, side: i8, moves: bool, tolerance: f64) -> Option<(f64, Kind)> {
        if side == 0 && !moves {
            return None;
        }
        let m = Seg::of(rect, on_x);
        let mut best: Option<(f64, Kind)> = None;
        let mut offer = |d: f64, kind: Kind| {
            if d.abs() > tolerance + SAME {
                return;
            }
            let better = best.is_none_or(|(b, k)| d.abs() < b.abs() - SAME || ((d.abs() - b.abs()).abs() <= SAME && kind < k));
            if better {
                best = Some((d, kind));
            }
        };
        let anchors = anchors(m, side, moves);
        for t in if on_x { &self.x } else { &self.y } {
            for &(pos, center) in &anchors {
                if fits(t, center, m) {
                    offer(t.pos - pos, t.kind);
                }
            }
        }
        if moves && m.b > m.a && self.prefs.spacing {
            for (d, _) in self.spacings(on_x, m) {
                offer(d, Kind::Spacing);
            }
        }
        if !moves && self.prefs.sizes {
            for o in &self.objects {
                let s = Seg::of(*o, on_x);
                let grow = (s.b - s.a) - (m.b - m.a);
                offer(if side < 0 { -grow } else { grow }, Kind::Size);
            }
        }
        if best.is_none() && self.prefs.grid {
            let scale = if on_x { self.scale_x } else { self.scale_y };
            for &(pos, _) in anchors.iter().filter(|a| !a.1) {
                let d = self.grid.nearest(on_x, scale, pos) - pos;
                if d.abs() <= tolerance + SAME && best.is_none_or(|(b, _)| d.abs() < b.abs()) {
                    best = Some((d, Kind::Grid));
                }
            }
        }
        best
    }

    /// The distances that give equal gaps, with the gaps that then are equal.
    fn spacings(&self, on_x: bool, m: Seg) -> Vec<(f64, Vec<(f64, f64)>)> {
        let mut row: Vec<Seg> = self.objects.iter().map(|o| Seg::of(*o, on_x)).filter(|s| s.beside(&m)).collect();
        row.sort_by(|p, q| p.a.total_cmp(&q.a).then(p.b.total_cmp(&q.b)));
        let size = m.b - m.a;
        let mut out = Vec::new();
        for pair in row.windows(2) {
            let (p, q) = (pair[0], pair[1]);
            let gap = q.a - p.b;
            if gap <= SAME {
                continue;
            }
            out.push((q.b + gap - m.a, vec![(p.b, q.a), (q.b, q.b + gap)]));
            out.push((p.a - gap - m.b, vec![(p.a - gap, p.a), (p.b, q.a)]));
            if gap > size {
                let free = (gap - size) / 2.0;
                out.push((p.b + free - m.a, vec![(p.b, p.b + free), (q.a - free, q.a)]));
            }
        }
        out
    }

    /// Adds the lines and labels that show why the rectangle is at its new position.
    fn explain(&self, on_x: bool, side: i8, moves: bool, kind: Kind, out: &mut Snap) {
        let m = Seg::of(out.rect, on_x);
        let point = |main: f64, other: f64| if on_x { (main, other) } else { (other, main) };
        // One line for each position, long enough for all objects at this position.
        let mut found: Vec<(f64, Kind, (f64, f64))> = Vec::new();
        for t in if on_x { &self.x } else { &self.y } {
            let hit = anchors(m, side, moves).iter().any(|&(pos, center)| fits(t, center, m) && (t.pos - pos).abs() <= SAME);
            if !hit {
                continue;
            }
            let span = (t.span.0.min(m.span.0), t.span.1.max(m.span.1));
            match found.iter_mut().find(|f| (f.0 - t.pos).abs() <= SAME) {
                Some(f) => *f = (f.0, f.1.min(t.kind), (f.2.0.min(span.0), f.2.1.max(span.1))),
                None => found.push((t.pos, t.kind, span)),
            }
        }
        for &(pos, kind, span) in &found {
            out.hits.push(Hit { kind, on_x, pos });
            out.lines.push(Line { kind, from: point(pos, span.0), to: point(pos, span.1) });
        }
        // The distance to the nearest object that is in line with the rectangle.
        let near = (if on_x { &self.x } else { &self.y })
            .iter()
            .filter(|t| t.object && found.iter().any(|f| (f.0 - t.pos).abs() <= SAME))
            .filter_map(|t| {
                let (before, after) = (m.span.0 - t.span.1, t.span.0 - m.span.1);
                match (before > SAME, after > SAME) {
                    (true, _) => Some((before, (t.span.1, m.span.0), t.pos)),
                    (_, true) => Some((after, (m.span.1, t.span.0), t.pos)),
                    _ => None,
                }
            })
            .min_by(|p, q| p.0.total_cmp(&q.0));
        if let Some((distance, (from, to), pos)) = near {
            out.labels.push(Label { from: point(pos, from), to: point(pos, to), text: self.text(!on_x, distance) });
        }
        let middle = (m.span.0 + m.span.1) / 2.0;
        if moves && m.b > m.a && self.prefs.spacing {
            let gaps = self.spacings(on_x, m).into_iter().find(|(d, _)| d.abs() <= SAME).map(|g| g.1).unwrap_or_default();
            if let Some(&(from, _)) = gaps.first() {
                out.hits.push(Hit { kind: Kind::Spacing, on_x, pos: from });
            }
            for (from, to) in gaps {
                let label = Label { from: point(from, middle), to: point(to, middle), text: self.text(on_x, to - from) };
                if !out.labels.contains(&label) {
                    out.labels.push(label);
                }
            }
        }
        let same_size = |o: &&RectF| {
            let s = Seg::of(**o, on_x);
            ((s.b - s.a) - (m.b - m.a)).abs() <= SAME
        };
        if let Some(o) = self.objects.iter().find(same_size).filter(|_| !moves && self.prefs.sizes) {
            let s = Seg::of(*o, on_x);
            let other = (s.span.0 + s.span.1) / 2.0;
            out.hits.push(Hit { kind: Kind::Size, on_x, pos: if side < 0 { m.a } else { m.b } });
            for (from, to, at) in [(s.a, s.b, other), (m.a, m.b, middle)] {
                out.labels.push(Label { from: point(from, at), to: point(to, at), text: self.text(on_x, to - from) });
            }
        }
        if kind == Kind::Grid {
            let pos = if moves || side < 0 { m.a } else { m.b };
            out.hits.push(Hit { kind, on_x, pos });
        }
    }

    fn text(&self, on_x: bool, px: f64) -> String {
        let scale = if on_x { self.scale_x } else { self.scale_y };
        self.unit.format(px, scale)
    }
}

/// The positions of the rectangle that can snap. The second value is `true` for the center.
fn anchors(m: Seg, side: i8, moves: bool) -> Vec<(f64, bool)> {
    match (moves, side) {
        (true, _) if m.b > m.a => vec![(m.a, false), (m.b, false), ((m.a + m.b) / 2.0, true)],
        (true, _) => vec![(m.a, false)],
        (_, s) if s < 0 => vec![(m.a, false)],
        (_, 0) => Vec::new(),
        _ => vec![(m.b, false)],
    }
}

/// Edges go to edges and centers to centers. Guides and points go to everything.
fn fits(t: &Target, center: bool, m: Seg) -> bool {
    t.kind == Kind::Guide || t.center == center || m.b <= m.a
}

fn apply(r: RectF, on_x: bool, side: i8, moves: bool, d: f64) -> RectF {
    let s = Seg::of(r, on_x);
    let s = match (moves, side) {
        (true, _) => s.shifted(d),
        (_, 0) => s,
        (_, i8::MIN..=-1) => Seg { a: s.a + d, ..s },
        _ => Seg { b: s.b + d, ..s },
    };
    if on_x { RectF { x: s.a, w: s.b - s.a, ..r } } else { RectF { y: s.a, h: s.b - s.a, ..r } }
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "view.snapSettings",
        label: "Snap Settings…",
        menu: "View",
        shortcut: None,
        description: "Set the snap targets and the snap distance. Only the given values change.",
    },
    CommandSpec {
        id: "view.snapQuery",
        label: "Test Snapping",
        menu: "View",
        shortcut: None,
        description: "Show where a rectangle or a point snaps, with the smart guides and distances",
    },
];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "view.snapSettings" => {
            static P: [ParamSpec; 11] = [
                ParamSpec::bool("enabled", "Snap", true),
                ParamSpec::bool("guides", "Guides", true),
                ParamSpec::bool("artboards", "Artboards", true),
                ParamSpec::bool("canvas", "Document bounds", true),
                ParamSpec::bool("selection", "Selection", true),
                ParamSpec::bool("slices", "Slices", true),
                ParamSpec::bool("layers", "Layers", true),
                ParamSpec::bool("spacing", "Equal spacing", true),
                ParamSpec::bool("sizes", "Equal sizes", true),
                ParamSpec::bool("grid", "Grid", false),
                ParamSpec::float("tolerance", "Distance on the screen", Unit::Pixels, 0.0, 100.0, 8.0),
            ];
            &P
        }
        "view.snapQuery" => {
            static P: [ParamSpec; 7] = [
                ParamSpec::float("x", "X", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("y", "Y", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("width", "Width (0 = point)", Unit::Pixels, 0.0, 1e6, 0.0),
                ParamSpec::float("height", "Height (0 = point)", Unit::Pixels, 0.0, 1e6, 0.0),
                ParamSpec::choice("handle", "Moving part", HANDLES, 0),
                ParamSpec::float("zoom", "Zoom (1 = 100 %)", Unit::None, 0.001, 1000.0, 1.0),
                ParamSpec::text("ids", "Moving layers (empty = none)", ""),
            ];
            &P
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "view.snapSettings" => settings(session, p),
        "view.snapQuery" => query(session, p),
        _ => return None,
    })
}

fn settings(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let old = session.v5.layout.prefs.snap;
    let new = SnapPrefs {
        enabled: p.bool("enabled", old.enabled)?,
        guides: p.bool("guides", old.guides)?,
        artboards: p.bool("artboards", old.artboards)?,
        canvas: p.bool("canvas", old.canvas)?,
        selection: p.bool("selection", old.selection)?,
        slices: p.bool("slices", old.slices)?,
        layers: p.bool("layers", old.layers)?,
        spacing: p.bool("spacing", old.spacing)?,
        sizes: p.bool("sizes", old.sizes)?,
        grid: p.bool("grid", old.grid)?,
        tolerance: number(p, "tolerance", old.tolerance, 0.0..=100.0)?,
    };
    session.v5.layout.prefs.snap = new;
    Ok(json!({"ok": true, "snap": new}))
}

fn query(session: &StudioSession, p: Params) -> Result<Value, String> {
    let range = -1e6..=1e6;
    let rect = RectF {
        x: number(p, "x", 0.0, range.clone())?,
        y: number(p, "y", 0.0, range)?,
        w: number(p, "width", 0.0, 0.0..=1e6)?,
        h: number(p, "height", 0.0, 0.0..=1e6)?,
    };
    let zoom = number(p, "zoom", 1.0, 0.001..=1000.0)?;
    let handle = handle(choice(p, "handle", HANDLES, 0)?);
    let moving = opt_ids(p, "ids")?.unwrap_or_default();
    let s = Scene::collect(session, &moving).snap(rect, handle, zoom);
    Ok(json!({
        "ok": true, "snapped": s.dx != 0.0 || s.dy != 0.0 || !s.hits.is_empty(), "dx": s.dx, "dy": s.dy,
        "x": s.rect.x, "y": s.rect.y, "width": s.rect.w, "height": s.rect.h, "targets": s.hits,
        "lines": s.lines, "labels": s.labels, "distance": neat(s.dx.hypot(s.dy)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> RectF {
        RectF { x, y, w, h }
    }

    fn only(f: impl Fn(&mut SnapPrefs)) -> SnapPrefs {
        let mut p = SnapPrefs {
            guides: false,
            artboards: false,
            canvas: false,
            selection: false,
            slices: false,
            layers: false,
            spacing: false,
            sizes: false,
            ..SnapPrefs::default()
        };
        f(&mut p);
        p
    }

    #[test]
    fn the_tolerance_is_in_pixels_of_the_screen() {
        let mut s = session(1000, 800);
        run_ok(&mut s, "view.newGuide", json!({"position": 300.25}));
        let scene = Scene::collect(&s, &[]);
        let at = |x: f64, zoom: f64| scene.snap(rect(x, 200.0, 50.0, 20.0), Handle::MOVE, zoom).rect.x;
        assert_eq!(at(293.0, 1.0), 300.25);
        assert_eq!(at(292.0, 1.0), 292.0, "8.25 pixels are too far");
        assert_eq!(at(292.0, 0.5), 300.25, "at 50 % the distance is 4 pixels of the screen");
        assert_eq!(at(299.0, 10.0), 299.0, "at 1000 % the distance is 12 pixels of the screen");
        // The right edge and the center go to the guide too.
        assert_eq!(at(249.0, 1.0), 250.25);
        assert_eq!(at(274.0, 1.0), 275.25);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(at(299.0, bad), 299.0);
        }
        assert_eq!(scene.snap(rect(f64::NAN, 0.0, 1.0, 1.0), Handle::MOVE, 1.0).dx, 0.0);
    }

    #[test]
    fn the_nearest_target_wins_and_a_guide_wins_a_tie() {
        let mut s = session(1000, 800);
        add_box(&mut s, "a", IRect::new(100, 100, 50, 50), 0);
        run_ok(&mut s, "view.newGuide", json!({"position": 104}));
        let scene = Scene::collect(&s, &[]);
        let snap = |x: f64| scene.snap(rect(x, 400.0, 500.0, 20.0), Handle::MOVE, 1.0);
        assert_eq!((snap(101.0).rect.x, snap(101.0).hits[0].kind), (100.0, Kind::LayerEdge));
        assert_eq!((snap(103.0).rect.x, snap(103.0).hits[0].kind), (104.0, Kind::Guide));
        assert_eq!((snap(102.0).rect.x, snap(102.0).hits[0].kind), (104.0, Kind::Guide), "the same distance");
        // A guide at the edge of the canvas has priority over the canvas.
        run_ok(&mut s, "view.newGuide", json!({"position": 0}));
        assert_eq!(Scene::collect(&s, &[]).snap(rect(3.0, 400.0, 400.0, 20.0), Handle::MOVE, 1.0).hits[0].kind, Kind::Guide);
    }

    #[test]
    fn edges_centers_lines_and_labels() {
        let mut s = session(1000, 800);
        let a = add_box(&mut s, "a", IRect::new(100, 100, 60, 40), 0);
        s.v5.layout.prefs.snap = only(|p| p.layers = true);
        let r = Scene::collect(&s, &[]).snap(rect(103.0, 200.0, 20.0, 20.0), Handle::MOVE, 1.0);
        assert_eq!((r.dx, r.dy), (-3.0, 0.0));
        assert_eq!(r.lines, [Line { kind: Kind::LayerEdge, from: (100.0, 100.0), to: (100.0, 220.0) }]);
        assert_eq!(r.labels, [Label { from: (100.0, 140.0), to: (100.0, 200.0), text: "60 px".into() }]);
        // Center to center: 130 - 10 = 120.
        let r = Scene::collect(&s, &[]).snap(rect(121.5, 200.0, 20.0, 20.0), Handle::MOVE, 1.0);
        assert_eq!((r.rect.x, r.hits[0].kind), (120.0, Kind::LayerCenter));
        // A point goes to edges and centers.
        assert_eq!(Scene::collect(&s, &[]).snap(rect(131.0, 142.0, 0.0, 0.0), Handle::MOVE, 1.0).rect, rect(130.0, 140.0, 0.0, 0.0));
        // The moving layer is not a target.
        assert!(Scene::collect(&s, &[a]).snap(rect(103.0, 200.0, 20.0, 20.0), Handle::MOVE, 1.0).hits.is_empty());
        // The labels use the unit of the rulers.
        run_ok(&mut s, "view.rulerSettings", json!({"unit": "in"}));
        s.doc.ppi = 100;
        let r = Scene::collect(&s, &[]).snap(rect(100.0, 240.0, 20.0, 20.0), Handle::MOVE, 1.0);
        assert!(r.labels[0].text.starts_with('1') && r.labels[0].text.ends_with(" in"), "{:?}", r.labels);
    }

    #[test]
    fn equal_spacing_and_equal_sizes() {
        let mut s = session(1000, 800);
        add_box(&mut s, "a", IRect::new(100, 100, 50, 50), 0);
        add_box(&mut s, "b", IRect::new(180, 100, 70, 50), 0);
        s.v5.layout.prefs.snap = only(|p| p.spacing = true);
        let scene = Scene::collect(&s, &[]);
        let snap = |x: f64, w: f64| scene.snap(rect(x, 110.0, w, 20.0), Handle::MOVE, 1.0);
        // The gap is 30, so the next object starts at 250 + 30.
        let r = snap(276.0, 40.0);
        assert_eq!((r.rect.x, r.hits[0].kind), (280.0, Kind::Spacing));
        assert_eq!(
            r.labels.iter().map(|l| (l.from.0, l.to.0, l.text.as_str())).collect::<Vec<_>>(),
            [(150.0, 180.0, "30 px"), (250.0, 280.0, "30 px")]
        );
        assert_eq!(snap(33.0, 40.0).rect.x, 30.0, "before the first object");
        assert_eq!(snap(158.0, 10.0).rect.x, 160.0, "between two objects");
        assert_eq!(scene.snap(rect(276.0, 400.0, 40.0, 20.0), Handle::MOVE, 1.0).dx, 0.0, "not in the same row");
        s.v5.layout.prefs.snap = only(|p| p.sizes = true);
        let scene = Scene::collect(&s, &[]);
        let r = scene.snap(rect(400.0, 300.0, 66.0, 200.0), Handle { x: 1, y: 0 }, 1.0);
        assert_eq!((r.rect, r.dx, r.hits[0].kind), (rect(400.0, 300.0, 70.0, 200.0), 4.0, Kind::Size));
        let r = scene.snap(rect(400.0, 300.0, 200.0, 47.0), Handle { x: 0, y: -1 }, 1.0);
        assert_eq!(r.rect, rect(400.0, 297.0, 200.0, 50.0), "the top side moves");
        assert_eq!(r.labels.len(), 2);
    }

    #[test]
    fn the_grid_is_the_last_choice() {
        let mut s = session(1000, 800);
        add_box(&mut s, "a", IRect::new(100, 100, 50, 50), 0);
        run_ok(&mut s, "view.gridSettings", json!({"spacing": 32, "subdivisions": 2}));
        s.v5.layout.prefs.snap = only(|p| (p.layers, p.grid) = (true, true));
        let scene = Scene::collect(&s, &[]);
        let r = scene.snap(rect(97.0, 401.0, 500.0, 17.0), Handle::MOVE, 1.0);
        assert_eq!((r.rect.x, r.rect.y), (100.0, 400.0), "the grid line at 96 is nearer, but the layer has priority");
        assert_eq!(r.hits.iter().map(|h| h.kind).collect::<Vec<_>>(), [Kind::LayerEdge, Kind::Grid]);
    }

    #[test]
    fn artboards_the_selection_and_slices_are_targets() {
        let mut s = session(1000, 800);
        let board = run_ok(&mut s, "layer.artboard.new", json!({"x": 200, "y": 100, "width": 300, "height": 200}));
        let id = board["id"].as_u64().unwrap() as u32;
        s.doc.has_selection = true;
        s.doc.selection = rect_mask(1000, 800, IRect::new(600, 500, 100, 100));
        let r = Scene::collect(&s, &[]).snap(rect(203.0, 503.0, 20.0, 20.0), Handle::MOVE, 1.0);
        assert_eq!((r.rect.x, r.rect.y), (200.0, 500.0));
        assert_eq!(r.hits.iter().map(|h| h.kind).collect::<Vec<_>>(), [Kind::Artboard, Kind::Selection]);
        assert!(Scene::collect(&s, &[id]).snap(rect(203.0, 350.0, 20.0, 20.0), Handle::MOVE, 1.0).hits.is_empty());
        // The example slices of a new document are not targets, a changed list is.
        let slice = s.web_slices.first().cloned();
        if let Some(mut slice) = slice {
            (slice.x, slice.y, slice.w, slice.h) = (700, 20, 77, 30);
            s.web_slices = vec![slice];
            let r = Scene::collect(&s, &[]).snap(rect(774.0, 350.0, 200.0, 20.0), Handle::MOVE, 1.0);
            assert_eq!((r.rect.x, r.hits[0].kind), (777.0, Kind::Slice));
        }
    }

    #[test]
    fn the_command_reports_the_result_and_the_settings_stay() {
        let mut s = session(500, 400);
        let steps = s.past.len();
        let r = run_ok(&mut s, "view.snapQuery", json!({"x": 4, "y": 200, "width": 10, "height": 10}));
        assert_eq!((r["x"].as_f64(), r["dx"].as_f64(), r["targets"][0]["kind"].as_str()), (Some(0.0), Some(-4.0), Some("canvas")));
        assert_eq!(run_ok(&mut s, "view.snapSettings", json!({"tolerance": 2}))["snap"]["tolerance"], 2.0);
        assert_eq!(run_ok(&mut s, "view.snapQuery", json!({"x": 4, "y": 90, "width": 10, "height": 10}))["dx"], 0.0);
        run_ok(&mut s, "view.snapSettings", json!({"enabled": false}));
        assert_eq!(run_ok(&mut s, "view.snapQuery", json!({"x": 1, "y": 1}))["snapped"], false);
        assert_eq!(s.v5.layout.prefs.snap.tolerance, 2.0);
        assert_eq!(s.past.len(), steps);
        assert!(run_err(&mut s, "view.snapSettings", json!({"tolerance": 1000})).contains("tolerance"));
        assert!(run_err(&mut s, "view.snapQuery", json!({"zoom": 0})).contains("zoom"));
        assert!(run_err(&mut s, "view.snapQuery", json!({"handle": "nose"})).contains("handle"));
    }

    #[test]
    fn one_call_is_fast_with_200_layers() {
        let mut s = session(4000, 4000);
        for i in 0..200i32 {
            add_box(&mut s, "x", IRect::new((i * 37) % 3900, (i * 91) % 3900, 20 + i as u32 % 50, 30), 0);
        }
        let scene = Scene::collect(&s, &[]);
        let mut best = f64::MAX;
        for i in 0..200 {
            let t = std::time::Instant::now();
            std::hint::black_box(scene.snap(rect(i as f64 * 17.3, i as f64 * 11.7, 80.0, 60.0), Handle::MOVE, 1.0));
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
        }
        println!("snap with 200 layers: {best:.4} ms");
        assert!(best < 1.0, "{best} ms");
    }
}
