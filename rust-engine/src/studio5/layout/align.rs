//! Align, distribute, arrange in a grid, and tidy up.
//!
//! All positions are whole pixels. The calculations use exact fractions and round one time for
//! each layer, so the same command two times gives the same result as one time.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{choice, layer_ids, opt_id, opt_ids};
use super::artboards;
use super::geom::{BOUNDS_NAMES, BoundsMode, IRect, Tree, layer_bounds, selection_bounds};
use super::moves::{Shift, run_shifts};
use super::units::{LengthUnit, opt_length, parse_length};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

/// The object that layers align to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlignTo {
    /// The selection if there is one. If not: the box around the layers, or for a single
    /// layer its artboard or the canvas.
    #[default]
    Auto,
    Layers,
    Selection,
    Canvas,
    Artboard,
    /// One layer that does not move.
    Key,
}

const TO_NAMES: &[&str] = &["auto", "layers", "selection", "canvas", "artboard", "key"];
const TO: [AlignTo; 6] = [AlignTo::Auto, AlignTo::Layers, AlignTo::Selection, AlignTo::Canvas, AlignTo::Artboard, AlignTo::Key];

/// The options of the align commands. The options bar of the Move tool shows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AlignOptions {
    pub to: AlignTo,
    pub bounds: BoundsMode,
}

/// The part of a layer that a command aligns or distributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    CenterX,
    Right,
    Top,
    CenterY,
    Bottom,
}

const EDGE_NAMES: &[&str] = &["left", "centerX", "right", "top", "centerY", "bottom"];
const EDGES: [Edge; 6] = [Edge::Left, Edge::CenterX, Edge::Right, Edge::Top, Edge::CenterY, Edge::Bottom];

impl Edge {
    fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::CenterX | Self::Right)
    }

    /// Two times the coordinate of the edge. The factor keeps centers exact.
    fn twice(self, r: IRect) -> i64 {
        match self {
            Self::Left => 2 * r.left(),
            Self::CenterX => r.left() + r.right(),
            Self::Right => 2 * r.right(),
            Self::Top => 2 * r.top(),
            Self::CenterY => r.top() + r.bottom(),
            Self::Bottom => 2 * r.bottom(),
        }
    }

    fn shift(self, id: u32, d: i64) -> Shift {
        let d = d.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        if self.horizontal() { Shift { id, dx: d, dy: 0 } } else { Shift { id, dx: 0, dy: d } }
    }
}

/// `a / b` rounded to the nearest whole number. A half goes up. `b` must be above 0.
fn div_round(a: i64, b: i64) -> i64 {
    (2 * a + b).div_euclid(2 * b)
}

/// One layer or group with its bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub id: u32,
    pub rect: IRect,
}

/// The movements that align each item to `reference`.
pub fn align_shifts(items: &[Item], edge: Edge, reference: impl Fn(&Item) -> IRect) -> Vec<Shift> {
    items
        .iter()
        // The division goes in the direction of 0, so a layer that is in the center within
        // half a pixel does not move again.
        .map(|it| edge.shift(it.id, (edge.twice(reference(it)) - edge.twice(it.rect)) / 2))
        .collect()
}

/// The movements that put equal distances between the edges or the centers of the items.
/// `span` gives the area for the first and the last item. `None` keeps these two in place.
pub fn distribute_shifts(items: &[Item], edge: Edge, span: Option<IRect>) -> Vec<Shift> {
    let mut order: Vec<&Item> = items.iter().collect();
    order.sort_by_key(|it| (edge.twice(it.rect), it.rect.left(), it.rect.top()));
    let n = order.len() as i64;
    if n < 2 {
        return Vec::new();
    }
    let (first, last) = (order[0].rect, order[order.len() - 1].rect);
    let (start, end) = match span {
        None => (edge.twice(first), edge.twice(last)),
        Some(area) => {
            // The first item starts at the start of the area, and the last item ends at its end.
            let (low, high) = if edge.horizontal() { (Edge::Left, Edge::Right) } else { (Edge::Top, Edge::Bottom) };
            (edge.twice(first) + low.twice(area) - low.twice(first), edge.twice(last) + high.twice(area) - high.twice(last))
        }
    };
    order
        .iter()
        .enumerate()
        .map(|(i, it)| {
            let target = start * (n - 1) + (end - start) * i as i64;
            edge.shift(it.id, div_round(target - edge.twice(it.rect) * (n - 1), 2 * (n - 1)))
        })
        .collect()
}

/// How [`spacing_shifts`] finds the free space between two items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spacing {
    /// Divides the free space equally between the outer edges of the items.
    Equal,
    /// Divides the free space of an area equally.
    Fill(IRect),
    /// A fixed distance. The item with this id stays in place, or the first item.
    Fixed(i64, Option<u32>),
}

/// The movements that put the same free space between neighbours.
pub fn spacing_shifts(items: &[Item], horizontal: bool, spacing: Spacing) -> Vec<Shift> {
    let (low, high, axis) = if horizontal { (Edge::Left, Edge::Right, Edge::Left) } else { (Edge::Top, Edge::Bottom, Edge::Top) };
    let (start_of, end_of) = (|r: IRect| low.twice(r) / 2, |r: IRect| high.twice(r) / 2);
    let mut order: Vec<&Item> = items.iter().collect();
    order.sort_by_key(|it| (start_of(it.rect), end_of(it.rect)));
    let n = order.len() as i64;
    if n < 2 {
        return Vec::new();
    }
    let sizes: i64 = order.iter().map(|it| end_of(it.rect) - start_of(it.rect)).sum();
    let mut start = start_of(order[0].rect);
    // The free space before item `i` is `free * i / parts`.
    let (free, parts) = match spacing {
        Spacing::Equal => {
            let end = order.iter().map(|it| end_of(it.rect)).max().unwrap_or(start);
            (end - start - sizes, n - 1)
        }
        Spacing::Fill(area) => {
            start = start_of(area);
            (end_of(area) - start - sizes, n - 1)
        }
        Spacing::Fixed(gap, _) => (gap, 1),
    };
    let mut before = 0;
    let mut out: Vec<(u32, i64)> = Vec::new();
    for (i, it) in order.iter().enumerate() {
        let target = start + before + div_round(free * i as i64, parts);
        out.push((it.id, target - start_of(it.rect)));
        before += end_of(it.rect) - start_of(it.rect);
    }
    if let Spacing::Fixed(_, Some(key)) = spacing {
        let fixed = out.iter().find(|o| o.0 == key).map_or(0, |o| o.1);
        out.iter_mut().for_each(|o| o.1 -= fixed);
    }
    out.into_iter().map(|(id, d)| axis.shift(id, d)).collect()
}

/// The row or the column of each item. Two items are in the same line if the center of one of
/// them is inside the other one on this axis.
pub fn lines(items: &[Item], rows: bool) -> Vec<usize> {
    let range = |r: IRect| if rows { (r.top(), r.bottom()) } else { (r.left(), r.right()) };
    let center2 = |r: IRect| range(r).0 + range(r).1;
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| (center2(items[i].rect), i));
    let mut out = vec![0; items.len()];
    let mut line = 0;
    let mut current: Vec<usize> = Vec::new();
    for i in order {
        let c = center2(items[i].rect);
        let (a, b) = range(items[i].rect);
        let joins = |&j: &usize| {
            let (ja, jb) = range(items[j].rect);
            let cj = ja + jb;
            (c > 2 * ja && c < 2 * jb) || (cj > 2 * a && cj < 2 * b)
        };
        // An item must agree with the first item of the line. If not, a slowly falling
        // sequence of items would become one line.
        if !current.first().is_none_or(joins) {
            line += 1;
            current.clear();
        }
        current.push(i);
        out[i] = line;
    }
    out
}

/// The position of an item inside its cell of a grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellAlign {
    Start,
    Center,
    End,
}

const CELL_NAMES: &[&str] = &["start", "center", "end"];
const CELLS: [CellAlign; 3] = [CellAlign::Start, CellAlign::Center, CellAlign::End];

/// Puts items into a grid at `(x, y)`. `cells` has the row and the column of each item. With
/// `equal`, all cells have the size of the largest item.
pub fn grid_shifts(items: &[Item], cells: &[(usize, usize)], origin: (i64, i64), gap: (i64, i64), align: CellAlign, equal: bool) -> Vec<Shift> {
    let count = |f: fn(&(usize, usize)) -> usize| cells.iter().map(f).max().map_or(0, |m| m + 1);
    let mut heights = vec![0i64; count(|c| c.0)];
    let mut widths = vec![0i64; count(|c| c.1)];
    for (it, &(r, c)) in items.iter().zip(cells) {
        widths[c] = widths[c].max(it.rect.w as i64);
        heights[r] = heights[r].max(it.rect.h as i64);
    }
    if equal {
        let (w, h) = (widths.iter().max().copied().unwrap_or(0), heights.iter().max().copied().unwrap_or(0));
        widths.fill(w);
        heights.fill(h);
    }
    let starts = |sizes: &[i64], first: i64, gap: i64| -> Vec<i64> {
        sizes
            .iter()
            .scan(first, |at, size| {
                let start = *at;
                *at += size + gap;
                Some(start)
            })
            .collect()
    };
    let (xs, ys) = (starts(&widths, origin.0, gap.0), starts(&heights, origin.1, gap.1));
    let inside = |space: i64| match align {
        CellAlign::Start => 0,
        CellAlign::Center => space / 2,
        CellAlign::End => space,
    };
    items
        .iter()
        .zip(cells)
        .map(|(it, &(r, c))| {
            let x = xs[c] + inside(widths[c] - it.rect.w as i64);
            let y = ys[r] + inside(heights[r] - it.rect.h as i64);
            let cut = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
            Shift { id: it.id, dx: cut(x - it.rect.left()), dy: cut(y - it.rect.top()) }
        })
        .collect()
}

/// The average free space between two items in neighbour cells of the same row (or column).
/// `None` if there are no such items.
fn average_gap(items: &[Item], cells: &[(usize, usize)], horizontal: bool) -> Option<i64> {
    let key = |i: usize| if horizontal { cells[i] } else { (cells[i].1, cells[i].0) };
    let range = |i: usize| {
        let r = items[i].rect;
        if horizontal { (r.left(), r.right()) } else { (r.top(), r.bottom()) }
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| (key(i), range(i)));
    let gaps: Vec<i64> = order
        .windows(2)
        .filter(|w| key(w[0]).0 == key(w[1]).0 && key(w[0]).1 + 1 == key(w[1]).1)
        // Items that overlap have no free space. A negative distance would make them overlap again.
        .map(|w| (range(w[1]).0 - range(w[0]).1).max(0))
        .collect();
    (!gaps.is_empty()).then(|| div_round(gaps.iter().sum(), gaps.len() as i64))
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "layer.align",
        label: "Align Layers…",
        menu: "Layer",
        shortcut: None,
        description: "Align layers and groups to each other, the selection, the canvas, an artboard or a key layer",
    },
    CommandSpec {
        id: "layer.align.leftEdges",
        label: "Align Left Edges",
        menu: "Layer",
        shortcut: None,
        description: "Align the left edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.align.horizontalCenters",
        label: "Align Horizontal Centers",
        menu: "Layer",
        shortcut: None,
        description: "Align the horizontal centers of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.align.rightEdges",
        label: "Align Right Edges",
        menu: "Layer",
        shortcut: None,
        description: "Align the right edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.align.topEdges",
        label: "Align Top Edges",
        menu: "Layer",
        shortcut: None,
        description: "Align the top edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.align.verticalCenters",
        label: "Align Vertical Centers",
        menu: "Layer",
        shortcut: None,
        description: "Align the vertical centers of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.align.bottomEdges",
        label: "Align Bottom Edges",
        menu: "Layer",
        shortcut: None,
        description: "Align the bottom edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute",
        label: "Distribute Layers…",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between edges or centers, or equal spacing between layers",
    },
    CommandSpec {
        id: "layer.distribute.leftEdges",
        label: "Distribute Left Edges",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between the left edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.horizontalCenters",
        label: "Distribute Horizontal Centers",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between the horizontal centers of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.rightEdges",
        label: "Distribute Right Edges",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between the right edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.topEdges",
        label: "Distribute Top Edges",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between the top edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.verticalCenters",
        label: "Distribute Vertical Centers",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between the vertical centers of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.bottomEdges",
        label: "Distribute Bottom Edges",
        menu: "Layer",
        shortcut: None,
        description: "Put equal distances between the bottom edges of the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.horizontally",
        label: "Distribute Spacing Horizontally",
        menu: "Layer",
        shortcut: None,
        description: "Put equal horizontal spacing between the layers in `ids`",
    },
    CommandSpec {
        id: "layer.distribute.vertically",
        label: "Distribute Spacing Vertically",
        menu: "Layer",
        shortcut: None,
        description: "Put equal vertical spacing between the layers in `ids`",
    },
    CommandSpec {
        id: "layer.alignOptions",
        label: "Align Options…",
        menu: "Layer",
        shortcut: None,
        description: "Set what layers align to, and if the bounds come from pixels or shapes",
    },
    CommandSpec {
        id: "layer.arrangeGrid",
        label: "Arrange in Grid…",
        menu: "Layer",
        shortcut: None,
        description: "Put layers into rows and columns with fixed spacing",
    },
    CommandSpec {
        id: "layer.tidyUp",
        label: "Tidy Up",
        menu: "Layer",
        shortcut: None,
        description: "Find the rows and columns of the layers in `ids`, and make the spacing equal",
    },
];

const BY_NAMES: &[&str] = &["horizontalSpacing", "verticalSpacing", "left", "centerX", "right", "top", "centerY", "bottom"];
const ORDER_NAMES: &[&str] = &["position", "layers"];
const IDS: ParamSpec = ParamSpec::text("ids", "Layer ids (empty = active layer)", "");
const KEY: ParamSpec = ParamSpec::int("keyId", "Key layer id", Unit::None, 0, i32::MAX, 0);
const ALIGN_TO: ParamSpec = ParamSpec::choice("to", "Align to", TO_NAMES, 0);
const BOUNDS: ParamSpec = ParamSpec::choice("bounds", "Bounds from", BOUNDS_NAMES, 0);

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "layer.align" => const { &[IDS, ParamSpec::choice("edge", "Edge", EDGE_NAMES, 0), ALIGN_TO, KEY, BOUNDS] },
        "layer.distribute" => {
            const {
                &[
                    IDS,
                    ParamSpec::choice("by", "Distribute", BY_NAMES, 0),
                    ParamSpec::text("spacing", "Spacing (empty = equal)", ""),
                    ALIGN_TO,
                    KEY,
                    BOUNDS,
                ]
            }
        }
        "layer.alignOptions" => const { &[ALIGN_TO, BOUNDS] },
        "layer.arrangeGrid" => {
            const {
                &[
                    IDS,
                    ParamSpec::int("columns", "Columns (0 = automatic)", Unit::None, 0, 1000, 0),
                    ParamSpec::int("gapX", "Horizontal gap", Unit::Pixels, -10_000, 10_000, 20),
                    ParamSpec::int("gapY", "Vertical gap", Unit::Pixels, -10_000, 10_000, 20),
                    ParamSpec::choice("cellAlign", "Position in cell", CELL_NAMES, 0),
                    ParamSpec::bool("equalCells", "Cells of equal size", false),
                    ParamSpec::choice("order", "Order", ORDER_NAMES, 0),
                    BOUNDS,
                ]
            }
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    let quick = [
        ("leftEdges", Edge::Left),
        ("horizontalCenters", Edge::CenterX),
        ("rightEdges", Edge::Right),
        ("topEdges", Edge::Top),
        ("verticalCenters", Edge::CenterY),
        ("bottomEdges", Edge::Bottom),
    ];
    let edge_of = |name: &str| quick.iter().find(|q| q.0 == name).map(|q| q.1);
    if let Some(name) = id.strip_prefix("layer.align.") {
        return edge_of(name).map(|e| align(session, p, e));
    }
    if let Some(name) = id.strip_prefix("layer.distribute.") {
        return match name {
            "horizontally" => Some(distribute(session, p, By::Spacing(true))),
            "vertically" => Some(distribute(session, p, By::Spacing(false))),
            _ => edge_of(name).map(|e| distribute(session, p, By::Edge(e))),
        };
    }
    Some(match id {
        "layer.align" => choice(p, "edge", EDGE_NAMES, 0).and_then(|e| align(session, p, EDGES[e])),
        "layer.distribute" => choice(p, "by", BY_NAMES, 0).and_then(|by| {
            let by = match by {
                0 => By::Spacing(true),
                1 => By::Spacing(false),
                n => By::Edge(EDGES[n - 2]),
            };
            distribute(session, p, by)
        }),
        "layer.alignOptions" => options(session, p),
        "layer.arrangeGrid" => arrange(session, p),
        "layer.tidyUp" => tidy_up(session, p),
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum By {
    Edge(Edge),
    /// Equal spacing. `true` is the horizontal direction.
    Spacing(bool),
}

/// The layers of a command: units with bounds, and the ids of layers without bounds.
struct Input {
    items: Vec<Item>,
    empty: Vec<u32>,
    to: AlignTo,
    key: Option<u32>,
}

/// The layers of a command: `layerIds`, `ids`, `id`, the selected layers or the active layer. One
/// layer alone stands for all layers that are linked with it.
fn target_ids(session: &StudioSession, p: Params) -> Result<Vec<u32>, String> {
    let c = &session.v5.compositor;
    let known = |id: &u32| session.doc.find_layer_index(*id).is_some();
    let mut ids = match opt_ids(p, "layerIds")? {
        Some(ids) if ids.is_empty() => return Err("`layerIds` must contain at least one layer id".into()),
        Some(ids) => ids,
        None => layer_ids(session, p)?,
    };
    if let Some(id) = ids.iter().find(|id| !known(id)) {
        return Err(format!("The document has no layer with the id {id}"));
    }
    let given = opt_ids(p, "layerIds")?.is_some() || opt_ids(p, "ids")?.is_some() || opt_id(p, "id")?.is_some();
    if !given && ids.iter().all(|id| c.selected.contains(id)) {
        ids = c.selected.iter().copied().filter(known).collect();
    }
    if let [one] = ids[..] {
        let linked = c.links.iter().filter(|g| g.contains(&one)).flatten();
        ids.extend(linked.copied().filter(|id| *id != one && known(id)).collect::<Vec<_>>());
    }
    Ok(ids)
}

fn read_input(session: &StudioSession, p: Params) -> Result<Input, String> {
    let defaults = session.v5.layout.prefs.align;
    let mode = BoundsMode::from_index(choice(p, "bounds", BOUNDS_NAMES, defaults.bounds.index())?);
    let to = TO[choice(p, "to", TO_NAMES, defaults.to as usize)?];
    let tree = Tree::new(&session.doc);
    let mut ids = target_ids(session, p)?;
    let mut key = opt_id(p, "keyId")?;
    if to == AlignTo::Key {
        let id = key.ok_or("Missing `keyId`")?;
        if tree.layer(id).is_none() {
            return Err(format!("The document has no layer with the id {id}"));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    } else {
        key = None;
    }
    let mut input = Input { items: Vec::new(), empty: Vec::new(), to, key };
    for id in tree.units(&ids) {
        match layer_bounds(session, &tree, id, mode) {
            Some(rect) => input.items.push(Item { id, rect }),
            None => input.empty.push(id),
        }
    }
    if input.items.is_empty() {
        return Err("The layers have no visible pixels".into());
    }
    if let Some(k) = key.filter(|k| !input.items.iter().any(|it| it.id == *k)) {
        return Err(format!("The key layer {k} has no visible pixels, or it is inside another layer of the list"));
    }
    Ok(input)
}

fn union_of(items: &[Item]) -> IRect {
    items.iter().map(|it| it.rect).reduce(IRect::union).unwrap_or_default()
}

/// The artboard that a layer aligns to. An artboard itself aligns to the canvas.
fn board_rect(session: &StudioSession, id: u32) -> Option<IRect> {
    let board = artboards::artboard_of(session, id)?;
    if board == id { Some(IRect::canvas(&session.doc)) } else { artboards::rect_of(session, &session.doc, board) }
}

/// The reference rectangle for each item.
fn references(session: &StudioSession, input: &Input) -> Result<Vec<IRect>, String> {
    let all = |r: IRect| vec![r; input.items.len()];
    let canvas = IRect::canvas(&session.doc);
    let selection = selection_bounds(&session.doc);
    Ok(match input.to {
        AlignTo::Auto => match (selection, input.items.as_slice()) {
            (Some(r), _) => all(r),
            (None, [one]) => all(board_rect(session, one.id).unwrap_or(canvas)),
            _ => all(union_of(&input.items)),
        },
        AlignTo::Layers => all(union_of(&input.items)),
        AlignTo::Selection => all(selection.ok_or("There is no selection")?),
        AlignTo::Canvas => all(canvas),
        AlignTo::Artboard => {
            let board = |it: &Item| board_rect(session, it.id).ok_or_else(|| format!("The layer {} is not on an artboard", it.id));
            input.items.iter().map(board).collect::<Result<_, _>>()?
        }
        AlignTo::Key => all(input.items.iter().find(|it| Some(it.id) == input.key).map(|it| it.rect).unwrap_or(canvas)),
    })
}

/// Runs the movements and describes the result.
fn finish(session: &mut StudioSession, label: &str, input: &Input, shifts: &[Shift]) -> Result<Value, String> {
    let moved = run_shifts(session, label, shifts, false)?;
    let (gx, gy) = (moved.growth.dx, moved.growth.dy);
    let layers: Vec<Value> = input
        .items
        .iter()
        .map(|it| {
            let s = shifts.iter().find(|s| s.id == it.id).copied().unwrap_or(Shift { id: it.id, dx: 0, dy: 0 });
            let r = it.rect.translate(s.dx, s.dy).translate(gx, gy);
            json!({"id": it.id, "dx": s.dx, "dy": s.dy, "bounds": r.json()})
        })
        .collect();
    let mut out = json!({"ok": true, "moved": moved.count, "layers": layers, "skipped": input.empty});
    moved.growth.report(&mut out);
    Ok(out)
}

fn align(session: &mut StudioSession, p: Params, edge: Edge) -> Result<Value, String> {
    let input = read_input(session, p)?;
    let refs = references(session, &input)?;
    let shifts: Vec<Shift> = input.items.iter().zip(&refs).flat_map(|(it, r)| align_shifts(std::slice::from_ref(it), edge, |_| *r)).collect();
    finish(session, "Align Layers", &input, &shifts)
}

fn distribute(session: &mut StudioSession, p: Params, by: By) -> Result<Value, String> {
    let input = read_input(session, p)?;
    let horizontal = match by {
        By::Edge(e) => e.horizontal(),
        By::Spacing(h) => h,
    };
    let scale = super::rulers::axis_scale(&session.doc, horizontal);
    let gap = opt_length(p, "spacing", LengthUnit::Px, scale)?;
    let area = match input.to {
        AlignTo::Auto | AlignTo::Layers | AlignTo::Key => None,
        _ => {
            let refs = references(session, &input)?;
            if refs.iter().any(|r| *r != refs[0]) {
                return Err("The layers must be on the same artboard".into());
            }
            Some(refs[0])
        }
    };
    let least = if area.is_some() || gap.is_some() { 2 } else { 3 };
    if input.items.len() < least {
        return Err(format!("This command needs at least {least} layers with visible pixels"));
    }
    let shifts = match (by, gap) {
        (By::Edge(_), Some(_)) => return Err("`spacing` works only with horizontalSpacing and verticalSpacing".into()),
        (By::Edge(e), None) => distribute_shifts(&input.items, e, area),
        (By::Spacing(h), Some(gap)) => spacing_shifts(&input.items, h, Spacing::Fixed(gap.round() as i64, input.key)),
        (By::Spacing(h), None) => spacing_shifts(&input.items, h, area.map_or(Spacing::Equal, Spacing::Fill)),
    };
    finish(session, "Distribute Layers", &input, &shifts)
}

fn options(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut o = session.v5.layout.prefs.align;
    o.to = TO[choice(p, "to", TO_NAMES, o.to as usize)?];
    o.bounds = BoundsMode::from_index(choice(p, "bounds", BOUNDS_NAMES, o.bounds.index())?);
    session.v5.layout.prefs.align = o;
    Ok(json!({"ok": true, "to": TO_NAMES[o.to as usize], "bounds": BOUNDS_NAMES[o.bounds.index()]}))
}

/// The reading order: rows from top to bottom, and in each row from left to right.
fn reading_order(items: &[Item]) -> Vec<usize> {
    let rows = lines(items, true);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| (rows[i], items[i].rect.left(), items[i].rect.top()));
    order
}

fn arrange(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut input = read_input(session, p)?;
    let columns = p.u32("columns", 0, 0..=1000)? as usize;
    let gap = (p.i32("gapX", 20, -10_000..=10_000)? as i64, p.i32("gapY", 20, -10_000..=10_000)? as i64);
    let align = CELLS[choice(p, "cellAlign", CELL_NAMES, 0)?];
    let equal = p.bool("equalCells", false)?;
    let order = if choice(p, "order", ORDER_NAMES, 0)? == 0 {
        reading_order(&input.items)
    } else {
        // The layer at the top of the Layers panel comes first.
        let tree = Tree::new(&session.doc);
        let mut order: Vec<usize> = (0..input.items.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(tree.index(input.items[i].id)));
        order
    };
    input.items = order.into_iter().map(|i| input.items[i]).collect();
    let n = input.items.len();
    let columns = if columns > 0 { columns } else { (n as f64).sqrt().ceil() as usize }.clamp(1, n);
    let cells: Vec<(usize, usize)> = (0..n).map(|i| (i / columns, i % columns)).collect();
    let all = union_of(&input.items);
    let shifts = grid_shifts(&input.items, &cells, (all.left(), all.top()), gap, align, equal);
    let mut out = finish(session, "Arrange in Grid", &input, &shifts)?;
    out["columns"] = json!(columns);
    out["rows"] = json!(n.div_ceil(columns));
    Ok(out)
}

fn tidy_up(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let input = read_input(session, p)?;
    if input.items.len() < 2 {
        return Err("This command needs at least 2 layers with visible pixels".into());
    }
    let items = &input.items;
    let rows = lines(items, true);
    let columns = lines(items, false);
    let mut cells: Vec<(usize, usize)> = rows.iter().copied().zip(columns.iter().copied()).collect();
    let mut sorted = cells.clone();
    sorted.sort_unstable();
    if sorted.windows(2).any(|w| w[0] == w[1]) {
        // Two layers want the same cell. Then the order in each row gives the column.
        let mut next = vec![0; items.len()];
        for i in reading_order(items) {
            cells[i] = (rows[i], next[rows[i]]);
            next[rows[i]] += 1;
        }
    }
    let gap = |key: &str, horizontal: bool| -> Result<i64, String> {
        match p.get(key).filter(|_| super::units::has_text(p, key)) {
            Some(v) => {
                let scale = super::rulers::axis_scale(&session.doc, horizontal);
                parse_length(v, LengthUnit::Px, scale).map(|v| v.round() as i64).map_err(|e| format!("`{key}`: {e}"))
            }
            None => Ok(average_gap(items, &cells, horizontal).unwrap_or(0)),
        }
    };
    let (gx, gy) = (gap("gapX", true)?, gap("gapY", false)?);
    let align = CELLS[choice(p, "cellAlign", CELL_NAMES, 0)?];
    let all = union_of(items);
    let shifts = grid_shifts(items, &cells, (all.left(), all.top()), (gx, gy), align, false);
    let mut out = finish(session, "Tidy Up", &input, &shifts)?;
    out["rows"] = json!(cells.iter().map(|c| c.0).max().map_or(0, |m| m + 1));
    out["columns"] = json!(cells.iter().map(|c| c.1).max().map_or(0, |m| m + 1));
    out["gapX"] = json!(gx);
    out["gapY"] = json!(gy);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    fn pos(s: &StudioSession, id: u32) -> (i32, i32) {
        let l = &s.doc.layers[s.doc.find_layer_index(id).unwrap()];
        (l.offset_x, l.offset_y)
    }

    fn boxes(s: &mut StudioSession, rects: &[(i32, i32, u32, u32)]) -> Vec<u32> {
        rects.iter().map(|&(x, y, w, h)| add_box(s, "box", IRect::new(x, y, w, h), 0)).collect()
    }

    #[test]
    fn the_six_align_commands_have_known_results() {
        let start = [(10, 5, 20, 10), (50, 40, 31, 20), (100, 70, 8, 25)];
        // The box around the layers is (10, 5) to (108, 95).
        for (id, want) in [
            ("layer.align.leftEdges", [(10, 5), (10, 40), (10, 70)]),
            ("layer.align.horizontalCenters", [(49, 5), (44, 40), (55, 70)]),
            ("layer.align.rightEdges", [(88, 5), (77, 40), (100, 70)]),
            ("layer.align.topEdges", [(10, 5), (50, 5), (100, 5)]),
            ("layer.align.verticalCenters", [(10, 45), (50, 40), (100, 38)]),
            ("layer.align.bottomEdges", [(10, 85), (50, 75), (100, 70)]),
        ] {
            let mut s = session(200, 100);
            let ids = boxes(&mut s, &start);
            run_ok(&mut s, id, json!({"ids": ids}));
            let got: Vec<_> = ids.iter().map(|&i| pos(&s, i)).collect();
            assert_eq!(got, want, "{id}");
            assert_eq!(s.past.len(), 1);
            let again = run_ok(&mut s, id, json!({"ids": ids}));
            assert_eq!(again["moved"], 0, "{id} two times is the same as one time");
            assert_eq!(s.past.len(), 1, "a command that moves nothing adds no undo step");
        }
    }

    #[test]
    fn layers_align_to_the_selection_the_canvas_and_a_key_layer() {
        let mut s = session(200, 100);
        let ids = boxes(&mut s, &[(10, 5, 20, 10), (50, 40, 30, 20)]);
        run_ok(&mut s, "layer.align", json!({"ids": ids, "edge": "right", "to": "canvas"}));
        assert_eq!((pos(&s, ids[0]).0, pos(&s, ids[1]).0), (180, 170));
        run_ok(&mut s, "layer.align", json!({"ids": ids, "edge": "top", "to": "key", "keyId": ids[1]}));
        assert_eq!((pos(&s, ids[0]).1, pos(&s, ids[1]).1), (40, 40));
        // The key layer does not have to be in the list.
        run_ok(&mut s, "layer.align", json!({"id": ids[0], "edge": "left", "to": "key", "keyId": ids[1]}));
        assert_eq!(pos(&s, ids[0]).0, 170);
        assert!(run_err(&mut s, "layer.align", json!({"ids": ids, "to": "selection"})).contains("no selection"));
        assert!(run_err(&mut s, "layer.align", json!({"ids": ids, "to": "key"})).contains("keyId"));
        assert!(run_err(&mut s, "layer.align", json!({"ids": ids, "to": "key", "keyId": 1})).contains("no visible pixels"));
        assert!(run_err(&mut s, "layer.align", json!({"ids": ids, "to": "artboard"})).contains("artboard"));
        s.doc.has_selection = true;
        s.doc.selection = rect_mask(200, 100, IRect::new(20, 10, 60, 50));
        // With `auto`, a selection has priority.
        run_ok(&mut s, "layer.align.leftEdges", json!({"ids": ids}));
        assert_eq!((pos(&s, ids[0]).0, pos(&s, ids[1]).0), (20, 20));
        s.doc.has_selection = false;
        // One layer without a selection aligns to the canvas.
        run_ok(&mut s, "layer.align.horizontalCenters", json!({"id": ids[0]}));
        assert_eq!(pos(&s, ids[0]).0, 90);
    }

    #[test]
    fn groups_and_masks_decide_the_bounds() {
        let mut s = session(300, 100);
        let g = add_group(&mut s, "g", 0);
        let a = add_box(&mut s, "a", IRect::new(100, 10, 20, 20), g);
        let b = add_box(&mut s, "b", IRect::new(150, 50, 30, 20), g);
        let c = add_box(&mut s, "c", IRect::new(10, 10, 60, 20), 0);
        let i = s.doc.find_layer_index(c).unwrap();
        s.doc.layers[i].has_mask = true;
        s.doc.layers[i].mask = rect_mask(300, 100, IRect::new(30, 0, 270, 100));
        // The visible part of `c` starts at 30. The group moves as one object.
        run_ok(&mut s, "layer.align.leftEdges", json!({"ids": [g, c]}));
        assert_eq!((pos(&s, a), pos(&s, b), pos(&s, c)), ((30, 10), (80, 50), (10, 10)));
        undo(&mut s);
        run_ok(&mut s, "layer.align.leftEdges", json!({"ids": [g, c], "bounds": "shape"}));
        assert_eq!((pos(&s, a), pos(&s, c)), ((10, 10), (10, 10)));
        // The options are the defaults for the next command.
        undo(&mut s);
        run_ok(&mut s, "layer.alignOptions", json!({"to": "canvas", "bounds": "shape"}));
        run_ok(&mut s, "layer.align.leftEdges", json!({"ids": [g, c]}));
        assert_eq!((pos(&s, a), pos(&s, c)), ((0, 10), (0, 10)));
    }

    #[test]
    fn a_locked_layer_can_be_the_reference() {
        let mut s = session(200, 100);
        let ids = boxes(&mut s, &[(10, 5, 20, 10), (50, 40, 30, 20)]);
        let lock = |s: &mut StudioSession, id| {
            let i = s.doc.find_layer_index(id).unwrap();
            s.doc.layers[i].flags.locked_position = true;
        };
        lock(&mut s, ids[0]);
        run_ok(&mut s, "layer.align.leftEdges", json!({"ids": ids}));
        assert_eq!((pos(&s, ids[0]).0, pos(&s, ids[1]).0), (10, 10));
        assert!(run_err(&mut s, "layer.align.rightEdges", json!({"ids": ids})).contains("locked"));
    }

    #[test]
    fn distribution_makes_the_distances_equal() {
        let rects = [(0, 0, 10, 10), (17, 0, 20, 10), (41, 0, 5, 10), (100, 0, 11, 10)];
        let items: Vec<Item> = rects.iter().enumerate().map(|(i, &(x, y, w, h))| Item { id: i as u32 + 1, rect: IRect::new(x, y, w, h) }).collect();
        let apply = |shifts: &[Shift]| -> Vec<Item> {
            let by = |id| shifts.iter().find(|s| s.id == id).unwrap();
            items.iter().map(|it| Item { id: it.id, rect: it.rect.translate(by(it.id).dx, by(it.id).dy) }).collect()
        };
        let left: Vec<i32> = apply(&distribute_shifts(&items, Edge::Left, None)).iter().map(|i| i.rect.x).collect();
        assert_eq!(left, [0, 33, 67, 100]);
        let out = apply(&distribute_shifts(&items, Edge::CenterX, None));
        // Centers from 5 to 105.5 with a distance of 33.5.
        let centers: Vec<f64> = out.iter().map(|i| i.rect.x as f64 + i.rect.w as f64 / 2.0).collect();
        for (c, want) in centers.iter().zip([5.0, 38.5, 72.0, 105.5]) {
            assert!((c - want).abs() <= 0.5, "{centers:?}");
        }
        // Free space: 111 - 46 = 65 pixels in 3 parts.
        let out = apply(&spacing_shifts(&items, true, Spacing::Equal));
        let gaps: Vec<i64> = out.windows(2).map(|w| w[1].rect.left() - w[0].rect.right()).collect();
        assert_eq!(gaps, [22, 21, 22]);
        assert_eq!((out[0].rect.x, out[3].rect.right()), (0, 111));
        assert!(spacing_shifts(&out, true, Spacing::Equal).iter().all(|s| s.dx == 0), "the result is stable");
        // A fixed distance around the third layer.
        let out = apply(&spacing_shifts(&items, true, Spacing::Fixed(8, Some(3))));
        assert_eq!(out.iter().map(|i| i.rect.x).collect::<Vec<_>>(), [-5, 13, 41, 54]);
        // The complete width of an area.
        let out = apply(&spacing_shifts(&items, true, Spacing::Fill(IRect::new(-10, 0, 196, 10))));
        assert_eq!((out[0].rect.x, out[3].rect.right()), (-10, 186));
        assert_eq!(out[1].rect.left() - out[0].rect.right(), 50);
    }

    #[test]
    fn a_wide_layer_does_not_reverse_the_order() {
        let items: Vec<Item> =
            [(0, 10), (20, 180), (50, 10)].iter().enumerate().map(|(i, &(x, w))| Item { id: i as u32 + 1, rect: IRect::new(x, 0, w, 5) }).collect();
        let shifts = spacing_shifts(&items, true, Spacing::Equal);
        let x: Vec<i32> = items.iter().zip(&shifts).map(|(i, s)| i.rect.x + s.dx).collect();
        assert_eq!(x, [0, 10, 190]);
    }

    #[test]
    fn the_distribute_command_checks_its_input() {
        let mut s = session(300, 100);
        let ids = boxes(&mut s, &[(0, 0, 10, 10), (200, 20, 20, 10), (90, 50, 30, 10)]);
        run_ok(&mut s, "layer.distribute.horizontally", json!({"ids": ids}));
        assert_eq!(ids.iter().map(|&i| pos(&s, i).0).collect::<Vec<_>>(), [0, 200, 90]);
        run_ok(&mut s, "layer.distribute", json!({"ids": ids, "by": "horizontalSpacing", "spacing": "5%"}));
        assert_eq!(ids.iter().map(|&i| pos(&s, i).0).collect::<Vec<_>>(), [0, 70, 25]);
        run_ok(&mut s, "layer.distribute", json!({"ids": ids, "by": "top", "to": "canvas"}));
        assert_eq!(ids.iter().map(|&i| pos(&s, i).1).collect::<Vec<_>>(), [0, 45, 90]);
        assert!(run_err(&mut s, "layer.distribute.topEdges", json!({"ids": [ids[0], ids[1]]})).contains("at least 3"));
        assert!(run_err(&mut s, "layer.distribute", json!({"ids": ids, "by": "top", "spacing": 5})).contains("spacing"));
        assert!(run_err(&mut s, "layer.distribute", json!({"ids": ids, "by": "x"})).contains("horizontalSpacing"));
        assert!(run_err(&mut s, "layer.distribute", json!({})).contains("at least 3"));
        // The empty background layer has no bounds and does not take part.
        let mut with_empty = ids.clone();
        with_empty.push(1);
        let r = run_ok(&mut s, "layer.distribute.vertically", json!({"ids": with_empty}));
        assert_eq!(r["skipped"], json!([1]));
    }

    #[test]
    fn a_grid_uses_the_largest_layer_of_each_row_and_column() {
        let mut s = session(500, 500);
        let ids = boxes(&mut s, &[(5, 7, 10, 10), (60, 5, 30, 20), (200, 9, 20, 5), (5, 100, 15, 15), (100, 90, 10, 40)]);
        let r = run_ok(&mut s, "layer.arrangeGrid", json!({"ids": ids, "columns": 3, "gapX": 4, "gapY": 6}));
        assert_eq!((r["rows"].as_u64(), r["columns"].as_u64()), (Some(2), Some(3)));
        let got: Vec<_> = ids.iter().map(|&i| pos(&s, i)).collect();
        assert_eq!(got, [(5, 5), (24, 5), (58, 5), (5, 31), (24, 31)]);
        undo(&mut s);
        run_ok(&mut s, "layer.arrangeGrid", json!({"ids": ids, "columns": 3, "gapX": 0, "gapY": 0, "equalCells": true, "cellAlign": "center"}));
        // Each cell has 30 x 40 pixels.
        let got: Vec<_> = ids.iter().map(|&i| pos(&s, i)).collect();
        assert_eq!(got, [(15, 20), (35, 15), (70, 22), (12, 57), (45, 45)]);
        // In layer order, the top layer is the first one.
        run_ok(&mut s, "layer.arrangeGrid", json!({"ids": ids, "columns": 1, "gapY": 0, "order": "layers"}));
        assert!(pos(&s, ids[4]).1 < pos(&s, ids[0]).1);
    }

    #[test]
    fn tidy_up_finds_rows_and_columns() {
        let mut s = session(500, 500);
        // Two rows and three columns with small errors. The middle of the second row is empty.
        let ids = boxes(&mut s, &[(10, 10, 40, 40), (63, 14, 40, 40), (111, 8, 40, 40), (12, 70, 40, 40), (113, 68, 40, 40)]);
        let r = run_ok(&mut s, "layer.tidyUp", json!({"ids": ids}));
        assert_eq!((r["rows"].as_u64(), r["columns"].as_u64()), (Some(2), Some(3)));
        let got: Vec<_> = ids.iter().map(|&i| pos(&s, i)).collect();
        let (gx, gy) = (r["gapX"].as_i64().unwrap() as i32, r["gapY"].as_i64().unwrap() as i32);
        assert_eq!(got, [(10, 8), (50 + gx, 8), (90 + 2 * gx, 8), (10, 48 + gy), (90 + 2 * gx, 48 + gy)]);
        assert_eq!(run_ok(&mut s, "layer.tidyUp", json!({"ids": ids}))["rows"], 2);
        // A single row keeps its order.
        let mut s = session(500, 500);
        let ids = boxes(&mut s, &[(100, 10, 20, 20), (10, 12, 20, 20), (45, 9, 20, 20)]);
        let r = run_ok(&mut s, "layer.tidyUp", json!({"ids": ids}));
        assert_eq!((r["rows"].as_u64(), r["gapX"].as_u64()), (Some(1), Some(25)));
        assert_eq!(ids.iter().map(|&i| pos(&s, i)).collect::<Vec<_>>(), [(100, 9), (10, 9), (55, 9)]);
        assert!(run_err(&mut s, "layer.tidyUp", json!({"id": ids[0]})).contains("at least 2"));
    }
}
