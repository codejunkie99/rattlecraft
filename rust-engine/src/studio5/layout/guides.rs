//! Guides with fractional positions, colors and locks, and the calculation of guide layouts.
//!
//! The base document has a list of guides with whole positions (`Document::guides`). Old code
//! reads and writes that list. This module keeps the complete guides in the area state and
//! writes the visible guides to the old list. If other code changes the old list, the module
//! accepts the change the next time that it needs the guides.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{choice, layer_ids, neat, opt_id, opt_ids, opt_number, opt_rgb};
use super::geom::{BOUNDS_NAMES, BoundsMode, IRect, MAX_POS, Tree, layer_bounds};
use super::units::{Length, LengthUnit, Scale, UNIT_NAMES, has_text, parse_length, unit_param};
use super::{Content, artboards};
use crate::rt_core::doc::{Document, Guide as OldGuide};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

/// The largest number of guides in one document. It protects the memory.
pub const MAX_GUIDES: usize = 100_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Guide {
    pub id: u32,
    pub horizontal: bool,
    /// The position in the document in pixels.
    pub pos: f64,
    /// `None` uses the default color of the application.
    pub color: Option<[u8; 3]>,
    pub locked: bool,
    pub hidden: bool,
    /// The layer id of the artboard that the guide belongs to. 0 is a guide of the canvas.
    pub artboard: u32,
}

impl Guide {
    fn old(&self) -> OldGuide {
        OldGuide { horizontal: self.horizontal, pos_px: self.pos.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32 }
    }

    fn json(&self, default_color: [u8; 3]) -> Value {
        json!({
            "id": self.id, "orientation": ORIENTATIONS[usize::from(self.horizontal)], "position": neat(self.pos),
            "color": self.color.unwrap_or(default_color), "locked": self.locked, "hidden": self.hidden,
            "artboard": self.artboard,
        })
    }
}

/// The list for old code: the visible guides with whole positions.
pub fn old_list(guides: &[Guide]) -> Vec<OldGuide> {
    guides.iter().filter(|g| !g.hidden).map(Guide::old).collect()
}

/// The guides of the document. The UI draws the entries that are not hidden.
pub fn current<'a>(content: &'a Content, doc: &Document) -> Cow<'a, [Guide]> {
    let visible = content.guides.iter().filter(|g| !g.hidden);
    if visible.clone().count() == doc.guides.len() && visible.zip(&doc.guides).all(|(g, o)| g.old() == *o) {
        return Cow::Borrowed(&content.guides);
    }
    Cow::Owned(accept(content, &doc.guides))
}

/// Combines the guides of the area with a list that other code changed.
fn accept(content: &Content, list: &[OldGuide]) -> Vec<Guide> {
    let list = &list[..list.len().min(MAX_GUIDES)];
    let mut guides = content.guides.clone();
    if guides.iter().filter(|g| !g.hidden).count() == list.len() {
        // The same number of guides: other code moved them. Keep the ids and the colors.
        for (g, old) in guides.iter_mut().filter(|g| !g.hidden).zip(list) {
            if g.old() != *old {
                g.horizontal = old.horizontal;
                g.pos = old.pos_px as f64;
            }
        }
        return guides;
    }
    let mut wanted: HashMap<(bool, i32), usize> = HashMap::new();
    for o in list {
        *wanted.entry((o.horizontal, o.pos_px)).or_default() += 1;
    }
    guides.retain(|g| {
        let old = g.old();
        g.hidden || wanted.get_mut(&(old.horizontal, old.pos_px)).filter(|n| **n > 0).map(|n| *n -= 1).is_some()
    });
    let mut next = content.next_guide_id.max(1);
    // Add the new guides in the order of the list. The first equal entries are the known ones.
    let mut fresh = wanted;
    for o in list.iter().rev() {
        if let Some(n) = fresh.get_mut(&(o.horizontal, o.pos_px)).filter(|n| **n > 0) {
            *n -= 1;
            guides.push(Guide { horizontal: o.horizontal, pos: o.pos_px as f64, ..Guide::default() });
        }
    }
    let first_new = guides.iter().position(|g| g.id == 0).unwrap_or(guides.len());
    guides[first_new..].reverse();
    for g in &mut guides[first_new..] {
        g.id = next;
        next = next.saturating_add(1);
    }
    guides
}

/// Accepts a change of the old list into the area state.
pub fn sync(session: &mut StudioSession) {
    if let Cow::Owned(guides) = current(&session.v5.layout.content, &session.doc) {
        let next = guides.iter().map(|g| g.id).max().unwrap_or(0).saturating_add(1);
        let content = &mut session.v5.layout.content;
        content.next_guide_id = content.next_guide_id.max(next);
        content.guides = guides;
        // A hidden guide with an equal position can change the order, so write the list again.
        publish(session);
    }
}

/// Writes the visible guides to the old list.
pub fn publish(session: &mut StudioSession) {
    session.doc.guides = old_list(&session.v5.layout.content.guides);
}

/// Adds guides to the state. The caller calls [`publish`] after the last change.
pub fn add(content: &mut Content, items: impl IntoIterator<Item = Guide>) -> Vec<u32> {
    let mut ids = Vec::new();
    for mut g in items {
        g.id = content.next_guide_id.max(1);
        content.next_guide_id = g.id.saturating_add(1);
        ids.push(g.id);
        content.guides.push(g);
    }
    ids
}

fn check_space(content: &Content, more: usize) -> Result<(), String> {
    if content.guides.len().saturating_add(more) > MAX_GUIDES {
        return Err(format!("A document can have at most {MAX_GUIDES} guides"));
    }
    Ok(())
}

const ORIENTATIONS: &[&str] = &["vertical", "horizontal"];

/// The number of columns or rows in one layout.
const MAX_CELLS: u32 = 1000;

/// The columns or the rows of a guide layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Cells {
    /// 0 means: as many as fit when `size` has a value, or none.
    pub count: u32,
    /// The width of a column or the height of a row. `None` divides the space equally.
    pub size: Option<Length>,
    pub gutter: Length,
}

/// The parameters of New Guide Layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LayoutSpec {
    pub columns: Cells,
    pub rows: Cells,
    pub margin_left: Length,
    pub margin_top: Length,
    pub margin_right: Length,
    pub margin_bottom: Length,
    /// Puts columns with a fixed width into the center of the space.
    pub center_columns: bool,
    /// Rounds each position to a whole pixel.
    pub whole_pixels: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutPreset {
    pub name: String,
    pub layout: LayoutSpec,
}

/// The calculated positions on one axis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisLayout {
    /// Positions of the guides from the start of the canvas or artboard, sorted, without duplicates.
    pub lines: Vec<f64>,
    /// The start and the end of each column or row.
    pub cells: Vec<(f64, f64)>,
}

/// Calculates the columns or rows for a length of `extent` pixels.
pub fn axis_layout(
    extent: f64,
    ppi: u32,
    cells: &Cells,
    margins: (Length, Length),
    center: bool,
    whole: bool,
    names: (&str, &str),
) -> Result<AxisLayout, String> {
    let scale = Scale::new(ppi, extent);
    let px = |l: Length, what: &str| l.px(scale).map_err(|e| format!("The {what}: {e}"));
    let (before, after) = (px(margins.0, "margin")?, px(margins.1, "margin")?);
    let inner = extent - before - after;
    let mut out = AxisLayout::default();
    let (one, many) = names;
    if cells.count > 0 || cells.size.is_some() {
        let gutter = px(cells.gutter, "gutter")?;
        if gutter < 0.0 {
            return Err("The gutter must not be negative".into());
        }
        let (count, size) = match cells.size {
            Some(size) => {
                let size = px(size, one)?;
                if size <= 0.0 {
                    return Err(format!("The size of a {one} must be larger than 0"));
                }
                // The small tolerance accepts sizes such as one third of the space.
                let fits = ((inner + gutter) / (size + gutter) + 1e-9).floor().clamp(0.0, MAX_CELLS as f64) as u32;
                let count = if cells.count == 0 { fits } else { cells.count };
                if count == 0 || count > fits {
                    let count = count.max(1);
                    let need = count as f64 * size + (count - 1) as f64 * gutter;
                    return Err(format!("{count} {many} need {} pixels, but the margins leave {} pixels", neat(need), neat(inner.max(0.0))));
                }
                (count, size)
            }
            None => {
                let count = cells.count;
                let size = (inner - (count - 1) as f64 * gutter) / count as f64;
                if size <= 0.0 {
                    return Err(format!("The gutters and margins leave no space for {count} {many} in {} pixels", neat(extent)));
                }
                (count, size)
            }
        };
        let total = count as f64 * size + (count - 1) as f64 * gutter;
        let start = before + if center { (inner - total) / 2.0 } else { 0.0 };
        for i in 0..count {
            // Each position comes from the index, so rounding errors do not add up.
            let a = start + i as f64 * (size + gutter);
            out.cells.push((a, a + size));
        }
        out.lines.extend(out.cells.iter().flat_map(|c| [c.0, c.1]));
    }
    if before != 0.0 {
        out.lines.push(before);
    }
    if after != 0.0 {
        out.lines.push(extent - after);
    }
    if whole {
        for v in &mut out.lines {
            *v = v.round();
        }
    }
    out.lines.sort_by(f64::total_cmp);
    // Without a gutter, one column ends where the next one starts.
    out.lines.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    Ok(out)
}

const PRESET_NAMES: &[&str] = &["Custom", "8 Column", "12 Column", "16 Column", "24 Column"];
const PRESET_COLUMNS: [u32; 5] = [0, 8, 12, 16, 24];

/// Presets that the application has without a saved preset.
fn built_in(index: usize) -> Option<LayoutSpec> {
    let count = *PRESET_COLUMNS.get(index)?;
    let gutter = Length { value: 20.0, unit: LengthUnit::Px };
    (count > 0).then(|| LayoutSpec { columns: Cells { count, size: None, gutter }, ..LayoutSpec::default() })
}

const TARGETS: &[&str] = &["canvas", "activeArtboard", "allArtboards"];

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "view.newGuide",
        label: "New Guide…",
        menu: "View",
        shortcut: None,
        description: "Add a guide at a position with a unit, on the canvas or on one artboard",
    },
    CommandSpec {
        id: "view.moveGuide",
        label: "Move Guide…",
        menu: "View",
        shortcut: None,
        description: "Move one guide to a position or by a distance",
    },
    CommandSpec {
        id: "view.editGuide",
        label: "Edit Guide…",
        menu: "View",
        shortcut: None,
        description: "Change the color, lock, visibility or artboard of guides",
    },
    CommandSpec { id: "view.deleteGuide", label: "Delete Guide…", menu: "View", shortcut: None, description: "Delete one guide" },
    CommandSpec {
        id: "view.lockGuides",
        label: "Lock Guides",
        menu: "View",
        shortcut: Some("Alt+Cmd+;"),
        description: "Lock or unlock all guides against moves and deletion",
    },
    CommandSpec {
        id: "view.listGuides",
        label: "List Guides",
        menu: "View",
        shortcut: None,
        description: "Show the positions and properties of all guides",
    },
    CommandSpec {
        id: "view.newGuideLayout",
        label: "New Guide Layout…",
        menu: "View",
        shortcut: None,
        description: "Add guides for columns, rows and margins of the canvas or of artboards",
    },
    CommandSpec {
        id: "view.newGuidesFromShape",
        label: "New Guides From Shape",
        menu: "View",
        shortcut: None,
        description: "Add guides at the edges of the layers in `ids`, or of the active layer",
    },
    CommandSpec {
        id: "view.saveGuidePreset",
        label: "Save Guide Layout Preset…",
        menu: "View",
        shortcut: None,
        description: "Save the parameters of a guide layout with a name",
    },
    CommandSpec {
        id: "view.deleteGuidePreset",
        label: "Delete Guide Layout Preset…",
        menu: "View",
        shortcut: None,
        description: "Delete a saved guide layout preset",
    },
    CommandSpec {
        id: "view.listGuidePresets",
        label: "List Guide Layout Presets",
        menu: "View",
        shortcut: None,
        description: "Show the built-in and the saved guide layout presets",
    },
];

pub const OVERRIDES: &[&str] = &["view.addGuideH", "view.addGuideV", "view.clearGuides"];

/// The parameters of the layout itself. `view.saveGuidePreset` has the same parameters.
macro_rules! layout_params {
    ($($first:expr),* $(,)?) => {
        const {
            &[
                $($first,)*
                ParamSpec::int("columns", "Columns", Unit::None, 0, MAX_CELLS as i32, 8),
                ParamSpec::text("columnWidth", "Column width (empty = automatic)", ""),
                ParamSpec::text("columnGutter", "Column gutter", "20"),
                ParamSpec::int("rows", "Rows", Unit::None, 0, MAX_CELLS as i32, 0),
                ParamSpec::text("rowHeight", "Row height (empty = automatic)", ""),
                ParamSpec::text("rowGutter", "Row gutter", "20"),
                ParamSpec::text("marginTop", "Top margin", "0"),
                ParamSpec::text("marginLeft", "Left margin", "0"),
                ParamSpec::text("marginBottom", "Bottom margin", "0"),
                ParamSpec::text("marginRight", "Right margin", "0"),
                ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                ParamSpec::bool("centerColumns", "Center columns", false),
                ParamSpec::bool("wholePixels", "Round to whole pixels", false),
            ]
        }
    };
}

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "view.addGuideH" | "view.addGuideV" => const { &[ParamSpec::text("pos", "Position (empty = center)", "")] },
        "view.clearGuides" => {
            const {
                &[
                    ParamSpec::int("artboard", "Artboard id (0 = all guides)", Unit::None, 0, i32::MAX, 0),
                    ParamSpec::bool("keepLocked", "Keep locked guides", false),
                ]
            }
        }
        "view.newGuide" => {
            const {
                &[
                    ParamSpec::choice("orientation", "Orientation", ORIENTATIONS, 0),
                    ParamSpec::text("position", "Position", "50%"),
                    ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                    ParamSpec::text("color", "Color (empty = default color)", ""),
                    ParamSpec::int("artboard", "Artboard id (0 = canvas)", Unit::None, 0, i32::MAX, 0),
                ]
            }
        }
        "view.moveGuide" => {
            const {
                &[
                    ParamSpec::int("id", "Guide id", Unit::None, 0, i32::MAX, 0),
                    ParamSpec::text("position", "New position", ""),
                    ParamSpec::text("delta", "Distance", ""),
                    ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                ]
            }
        }
        "view.editGuide" => {
            const {
                &[
                    ParamSpec::text("ids", "Guide ids (empty = all guides)", ""),
                    ParamSpec::color("color", "Color", DEFAULT_COLOR),
                    ParamSpec::bool("locked", "Locked", false),
                    ParamSpec::bool("hidden", "Hidden", false),
                ]
            }
        }
        "view.deleteGuide" => const { &[ParamSpec::text("ids", "Guide ids", "")] },
        "view.newGuideLayout" => layout_params!(
            ParamSpec::choice("preset", "Preset", PRESET_NAMES, 0),
            ParamSpec::text("savedPreset", "Saved preset", ""),
            ParamSpec::choice("target", "Target", TARGETS, 0),
            ParamSpec::text("color", "Color (empty = default color)", ""),
            ParamSpec::bool("clear", "Clear existing guides", false),
        ),
        "view.saveGuidePreset" => layout_params!(ParamSpec::text("name", "Name", "My Layout")),
        "view.deleteGuidePreset" => const { &[ParamSpec::text("name", "Name", "My Layout")] },
        _ => &[],
    }
}

/// The first color of guides: the light cyan that the canvas used before.
pub const DEFAULT_COLOR: [u8; 3] = [74, 255, 255];

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "view.addGuideH" => quick_guide(session, p, true),
        "view.addGuideV" => quick_guide(session, p, false),
        "view.clearGuides" => clear(session, p),
        "view.newGuide" => new_guide(session, p),
        "view.moveGuide" => move_guide(session, p),
        "view.editGuide" => edit(session, p),
        "view.deleteGuide" => delete(session, p),
        "view.lockGuides" => lock_all(session, p),
        "view.listGuides" => Ok(list(session)),
        "view.newGuideLayout" => new_layout(session, p),
        "view.newGuidesFromShape" => from_shape(session, p),
        "view.saveGuidePreset" => save_preset(session, p),
        "view.deleteGuidePreset" => delete_preset(session, p),
        "view.listGuidePresets" => Ok(list_presets(session)),
        _ => return None,
    })
}

fn axis(doc: &Document, horizontal: bool) -> Scale {
    super::rulers::axis_scale(doc, !horizontal)
}

/// Adds one undo step, changes the guides, and writes the old list.
fn change<T>(session: &mut StudioSession, label: &str, f: impl FnOnce(&mut Content) -> T) -> T {
    session.push_history(label);
    let out = f(&mut session.v5.layout.content);
    publish(session);
    out
}

fn quick_guide(session: &mut StudioSession, p: Params, horizontal: bool) -> Result<Value, String> {
    sync(session);
    let scale = axis(&session.doc, horizontal);
    let pos = match p.get("pos").filter(|_| has_text(p, "pos")) {
        Some(v) => parse_length(v, LengthUnit::Px, scale).map_err(|e| format!("`pos`: {e}"))?,
        None => (scale.extent / 2.0).floor(),
    };
    check_space(&session.v5.layout.content, 1)?;
    let ids = change(session, "New Guide", |c| add(c, [Guide { horizontal, pos, ..Guide::default() }]));
    Ok(json!({"ok": true, "guides": session.v5.layout.content.guides.len(), "id": ids[0], "position": neat(pos)}))
}

fn clear(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let artboard = opt_id(p, "artboard")?;
    let keep_locked = p.bool("keepLocked", false)?;
    let stays = |g: &Guide| (keep_locked && g.locked) || artboard.is_some_and(|a| g.artboard != a);
    let before = session.v5.layout.content.guides.len();
    let after = session.v5.layout.content.guides.iter().filter(|g| stays(g)).count();
    if after != before {
        change(session, "Clear Guides", |c| c.guides.retain(stays));
    }
    Ok(json!({"ok": true, "guides": after, "removed": before - after}))
}

fn opt_color(p: Params) -> Result<Option<[u8; 3]>, String> {
    if has_text(p, "color") { opt_rgb(p, "color") } else { Ok(None) }
}

fn new_guide(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let horizontal = choice(p, "orientation", ORIENTATIONS, 0)? == 1;
    let rulers = session.v5.layout.view.rulers;
    let unit = unit_param(p, "unit", LengthUnit::Px)?;
    let color = opt_color(p)?;
    let artboard = opt_id(p, "artboard")?.unwrap_or(0);
    let (origin, extent) = if artboard > 0 {
        let r = artboards::required_rect(session, artboard)?;
        if horizontal { (r.y as f64, r.h as f64) } else { (r.x as f64, r.w as f64) }
    } else if horizontal {
        (rulers.origin_y, session.doc.h as f64)
    } else {
        (rulers.origin_x, session.doc.w as f64)
    };
    let scale = Scale::new(session.doc.ppi, extent);
    let half = json!("50%");
    let v = p.get("position").filter(|_| has_text(p, "position")).unwrap_or(&half);
    let pos = in_range(origin + parse_length(v, unit, scale).map_err(|e| format!("`position`: {e}"))?)?;
    check_space(&session.v5.layout.content, 1)?;
    let guide = Guide { horizontal, pos, color, artboard, ..Guide::default() };
    let ids = change(session, "New Guide", |c| add(c, [guide]));
    let content = &session.v5.layout.content;
    let mut out = content.guides[content.guides.len() - 1].json(session.v5.layout.prefs.guide_color);
    out["ok"] = json!(true);
    out["id"] = json!(ids[0]);
    out["guides"] = json!(content.guides.len());
    Ok(out)
}

fn in_range(pos: f64) -> Result<f64, String> {
    if pos.is_finite() && pos.abs() <= MAX_POS as f64 {
        Ok(pos)
    } else {
        Err(format!("The position of a guide must be between -{MAX_POS} and {MAX_POS} pixels"))
    }
}

fn index_of(content: &Content, id: u32) -> Result<usize, String> {
    content.guides.iter().position(|g| g.id == id).ok_or_else(|| format!("The document has no guide with the id {id}"))
}

fn check_unlocked(content: &Content, index: usize) -> Result<(), String> {
    if content.guides_locked {
        return Err("The guides are locked. Use view.lockGuides to unlock them.".into());
    }
    let g = &content.guides[index];
    if g.locked { Err(format!("The guide {} is locked", g.id)) } else { Ok(()) }
}

fn move_guide(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let id = super::args::required_id(p, "id")?;
    let content = &session.v5.layout.content;
    let index = index_of(content, id)?;
    check_unlocked(content, index)?;
    let g = &content.guides[index];
    let unit = unit_param(p, "unit", LengthUnit::Px)?;
    let scale = axis(&session.doc, g.horizontal);
    let read =
        |key: &str| p.get(key).filter(|_| has_text(p, key)).map(|v| parse_length(v, unit, scale).map_err(|e| format!("`{key}`: {e}"))).transpose();
    let rulers = session.v5.layout.view.rulers;
    let pos = match (read("position")?, read("delta")?) {
        (Some(_), Some(_)) => return Err("Use `position` or `delta`, not both".into()),
        (Some(v), None) => v + if g.horizontal { rulers.origin_y } else { rulers.origin_x },
        (None, Some(d)) => g.pos + d,
        (None, None) => return Err("Missing `position` or `delta`".into()),
    };
    let pos = in_range(pos)?;
    if pos != g.pos {
        change(session, "Move Guide", |c| c.guides[index].pos = pos);
    }
    Ok(json!({"ok": true, "id": id, "position": neat(pos), "guides": session.v5.layout.content.guides.len()}))
}

/// The guides in `ids` or `id`. `None` means that the caller gives no guide.
fn guide_indices(content: &Content, p: Params) -> Result<Option<Vec<usize>>, String> {
    let ids = match (opt_ids(p, "ids")?, opt_id(p, "id")?) {
        (Some(ids), _) => ids,
        (None, Some(id)) => vec![id],
        (None, None) => return Ok(None),
    };
    let by_id: HashMap<u32, usize> = content.guides.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
    let find = |id: &u32| by_id.get(id).copied().ok_or_else(|| format!("The document has no guide with the id {id}"));
    ids.iter().map(find).collect::<Result<Vec<_>, _>>().map(Some)
}

fn edit(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let content = &session.v5.layout.content;
    let targets = guide_indices(content, p)?.unwrap_or_else(|| (0..content.guides.len()).collect());
    let color = opt_color(p)?;
    let locked = p.get("locked").map(|_| p.bool("locked", false)).transpose()?;
    let hidden = p.get("hidden").map(|_| p.bool("hidden", false)).transpose()?;
    // 0 is a valid value here: it makes a guide of the canvas.
    let artboard = opt_number(p, "artboard", 0.0..=u32::MAX as f64)?.map(|v| v as u32);
    if let Some(a) = artboard.filter(|&a| a > 0) {
        artboards::required_rect(session, a)?;
    }
    if color.is_none() && locked.is_none() && hidden.is_none() && artboard.is_none() {
        return Err("Missing `color`, `locked`, `hidden` or `artboard`".into());
    }
    let changed = |g: &Guide| Guide {
        color: color.or(g.color),
        locked: locked.unwrap_or(g.locked),
        hidden: hidden.unwrap_or(g.hidden),
        artboard: artboard.unwrap_or(g.artboard),
        ..g.clone()
    };
    if targets.iter().any(|&i| changed(&content.guides[i]) != content.guides[i]) {
        change(session, "Edit Guides", |c| {
            for &i in &targets {
                c.guides[i] = changed(&c.guides[i]);
            }
        });
    }
    let content = &session.v5.layout.content;
    let list: Vec<Value> = targets.iter().map(|&i| content.guides[i].json(session.v5.layout.prefs.guide_color)).collect();
    Ok(json!({"ok": true, "changed": targets.len(), "items": list}))
}

fn delete(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let content = &session.v5.layout.content;
    let targets: BTreeSet<usize> = guide_indices(content, p)?.ok_or("Missing `id` or `ids`")?.into_iter().collect();
    for &i in &targets {
        check_unlocked(content, i)?;
    }
    if !targets.is_empty() {
        change(session, "Delete Guide", |c| {
            let mut i = 0;
            c.guides.retain(|_| {
                i += 1;
                !targets.contains(&(i - 1))
            });
        });
    }
    Ok(json!({"ok": true, "removed": targets.len(), "guides": session.v5.layout.content.guides.len()}))
}

fn lock_all(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let content = &mut session.v5.layout.content;
    let locked = p.bool("locked", !content.guides_locked)?;
    if locked != content.guides_locked {
        content.guides_locked = locked;
        session.dirty = true;
    }
    Ok(json!({"ok": true, "locked": locked}))
}

fn list(session: &StudioSession) -> Value {
    let l = &session.v5.layout;
    let guides = current(&l.content, &session.doc);
    let items: Vec<Value> = guides.iter().map(|g| g.json(l.prefs.guide_color)).collect();
    json!({"ok": true, "guides": items.len(), "locked": l.content.guides_locked, "items": items})
}

/// Reads the parameters of a layout. `base` gives the values of a preset.
fn read_layout(p: Params, base: Option<LayoutSpec>) -> Result<LayoutSpec, String> {
    if let Some(preset) = base {
        // A dialog sends all fields. The preset is the choice of the user, so it has priority.
        return Ok(preset);
    }
    let unit = unit_param(p, "unit", LengthUnit::Px)?;
    let length = |key: &str| -> Result<Option<Length>, String> {
        match p.get(key).filter(|_| has_text(p, key)) {
            None => Ok(None),
            Some(v) => Length::parse(v, unit).map(Some).map_err(|e| format!("`{key}`: {e}")),
        }
    };
    let zero = Length { value: 0.0, unit };
    // A size without a number means: as many as fit.
    let cells = |count: &str, size: &str, gutter: &str, default: u32| -> Result<Cells, String> {
        let size = length(size)?;
        let count = p.u32(count, if size.is_some() { 0 } else { default }, 0..=MAX_CELLS)?;
        let gutter = length(gutter)?.unwrap_or(Length { value: 20.0, unit: LengthUnit::Px });
        Ok(Cells { count, size, gutter })
    };
    Ok(LayoutSpec {
        columns: cells("columns", "columnWidth", "columnGutter", 8)?,
        rows: cells("rows", "rowHeight", "rowGutter", 0)?,
        margin_left: length("marginLeft")?.unwrap_or(zero),
        margin_top: length("marginTop")?.unwrap_or(zero),
        margin_right: length("marginRight")?.unwrap_or(zero),
        margin_bottom: length("marginBottom")?.unwrap_or(zero),
        center_columns: p.bool("centerColumns", false)?,
        whole_pixels: p.bool("wholePixels", false)?,
    })
}

/// Calculates the guides of a layout for the rectangle of the canvas or of one artboard.
/// The first result has the vertical guides (columns), the second the horizontal guides (rows).
pub fn layout_for(spec: &LayoutSpec, rect: IRect, ppi: u32) -> Result<(AxisLayout, AxisLayout), String> {
    let columns = axis_layout(
        rect.w as f64,
        ppi,
        &spec.columns,
        (spec.margin_left, spec.margin_right),
        spec.center_columns,
        spec.whole_pixels,
        ("column", "columns"),
    )?;
    let rows = axis_layout(rect.h as f64, ppi, &spec.rows, (spec.margin_top, spec.margin_bottom), false, spec.whole_pixels, ("row", "rows"))?;
    Ok((columns, rows))
}

fn new_layout(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let preset = match p.str("savedPreset")?.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => Some(
            session
                .v5
                .layout
                .prefs
                .guide_presets
                .iter()
                .find(|x| x.name == name)
                .map(|x| x.layout)
                .ok_or_else(|| format!("There is no saved guide layout preset with the name {name:?}"))?,
        ),
        None => built_in(choice(p, "preset", PRESET_NAMES, 0)?),
    };
    let spec = read_layout(p, preset)?;
    let color = opt_color(p)?;
    let clear = p.bool("clear", false)?;
    let targets: Vec<(u32, IRect)> = match choice(p, "target", TARGETS, 0)? {
        0 => vec![(0, IRect::canvas(&session.doc))],
        1 => {
            let active = session.doc.layers.get(session.active_layer_idx()).map_or(0, |l| l.id);
            let id = artboards::artboard_of(session, active).ok_or("The active layer is not on an artboard")?;
            vec![(id, artboards::required_rect(session, id)?)]
        }
        _ => {
            let all = artboards::live(session, &session.doc);
            if all.is_empty() {
                return Err("The document has no artboard".into());
            }
            all.iter().map(|a| (a.layer_id, a.rect)).collect()
        }
    };
    let ppi = session.doc.ppi;
    let mut fresh: Vec<Guide> = Vec::new();
    let mut report = Vec::new();
    for &(artboard, rect) in &targets {
        let (columns, rows) = layout_for(&spec, rect, ppi)?;
        for (horizontal, origin, axis) in [(false, rect.x, &columns), (true, rect.y, &rows)] {
            for &v in &axis.lines {
                fresh.push(Guide { horizontal, pos: in_range(origin as f64 + v)?, color, artboard, ..Guide::default() });
            }
        }
        let cells = |a: &AxisLayout| -> Vec<Value> { a.cells.iter().map(|c| json!([neat(c.0), neat(c.1)])).collect() };
        report.push(json!({"artboard": artboard, "columns": cells(&columns), "rows": cells(&rows)}));
    }
    if fresh.is_empty() {
        return Err("The layout has no columns, no rows and no margins".into());
    }
    let ids: BTreeSet<u32> = targets.iter().map(|t| t.0).collect();
    let content = &session.v5.layout.content;
    let old = if clear { content.guides.iter().filter(|g| ids.contains(&g.artboard)).count() } else { 0 };
    if old > 0 && content.guides_locked {
        return Err("The guides are locked. Use view.lockGuides to unlock them.".into());
    }
    check_space(content, fresh.len())?;
    let added = change(session, "New Guide Layout", |c| {
        if clear {
            c.guides.retain(|g| !ids.contains(&g.artboard));
        }
        add(c, fresh)
    });
    Ok(json!({
        "ok": true, "added": added.len(), "removed": old, "guides": session.v5.layout.content.guides.len(),
        "layouts": report,
    }))
}

fn from_shape(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    sync(session);
    let ids = layer_ids(session, p)?;
    let mode = BoundsMode::from_index(choice(p, "bounds", BOUNDS_NAMES, 1)?);
    let edges = p.bool("edges", true)?;
    let centers = p.bool("centers", false)?;
    if !edges && !centers {
        return Err("`edges` or `centers` must be true".into());
    }
    let color = opt_color(p)?;
    let tree = Tree::new(&session.doc);
    let mut lines: Vec<(bool, f64)> = Vec::new();
    let mut count = 0;
    for id in tree.units(&ids) {
        let Some(b) = layer_bounds(session, &tree, id, mode) else { continue };
        count += 1;
        let (l, t, r, bottom) = (b.left() as f64, b.top() as f64, b.right() as f64, b.bottom() as f64);
        if edges {
            lines.extend([(false, l), (false, r), (true, t), (true, bottom)]);
        }
        if centers {
            lines.extend([(false, (l + r) / 2.0), (true, (t + bottom) / 2.0)]);
        }
    }
    if count == 0 {
        return Err("The layers have no visible pixels and no shape".into());
    }
    lines.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    lines.dedup();
    check_space(&session.v5.layout.content, lines.len())?;
    let fresh = lines.iter().map(|&(horizontal, pos)| Guide { horizontal, pos, color, ..Guide::default() });
    let fresh: Vec<Guide> = fresh.collect();
    let added = change(session, "New Guides From Shape", |c| add(c, fresh));
    Ok(json!({"ok": true, "layers": count, "added": added.len(), "ids": added, "guides": session.v5.layout.content.guides.len()}))
}

fn save_preset(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let name = p.str_or("name", "My Layout")?.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err("`name` must have 1 to 100 characters".into());
    }
    if PRESET_NAMES.iter().any(|n| n.eq_ignore_ascii_case(name)) {
        return Err(format!("{name:?} is the name of a built-in preset"));
    }
    let layout = read_layout(p, None)?;
    // A preset that cannot work on the present canvas is most likely a mistake.
    layout_for(&layout, IRect::canvas(&session.doc), session.doc.ppi)?;
    let presets = &mut session.v5.layout.prefs.guide_presets;
    let known = presets.iter().position(|x| x.name == name);
    match known {
        Some(i) => presets[i].layout = layout,
        None if presets.len() >= 1000 => return Err("There are already 1000 saved presets".into()),
        None => presets.push(LayoutPreset { name: name.to_string(), layout }),
    }
    let replaced = known.is_some();
    Ok(json!({"ok": true, "name": name, "replaced": replaced, "presets": presets.len()}))
}

fn delete_preset(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let name = p.required_str("name")?.trim();
    let presets = &mut session.v5.layout.prefs.guide_presets;
    let before = presets.len();
    presets.retain(|x| x.name != name);
    if presets.len() == before {
        return Err(format!("There is no saved guide layout preset with the name {name:?}"));
    }
    Ok(json!({"ok": true, "name": name, "presets": presets.len()}))
}

fn list_presets(session: &StudioSession) -> Value {
    let cells = |c: &Cells| json!({"count": c.count, "size": c.size.map(length_text), "gutter": length_text(c.gutter)});
    let entry = |name: &str, s: &LayoutSpec, saved: bool| {
        let margins = [s.margin_top, s.margin_left, s.margin_bottom, s.margin_right].map(length_text);
        json!({
            "name": name, "saved": saved, "columns": cells(&s.columns), "rows": cells(&s.rows), "margins": margins,
            "centerColumns": s.center_columns, "wholePixels": s.whole_pixels,
        })
    };
    let mut items: Vec<Value> = (1..PRESET_NAMES.len()).filter_map(|i| built_in(i).map(|s| entry(PRESET_NAMES[i], &s, false))).collect();
    items.extend(session.v5.layout.prefs.guide_presets.iter().map(|x| entry(&x.name, &x.layout, true)));
    json!({"ok": true, "count": items.len(), "presets": items})
}

fn length_text(l: Length) -> String {
    format!("{} {}", neat(l.value), l.unit.name())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    fn positions(s: &StudioSession, horizontal: bool) -> Vec<f64> {
        s.v5.layout.content.guides.iter().filter(|g| g.horizontal == horizontal).map(|g| g.pos).collect()
    }

    fn old(s: &StudioSession) -> Vec<(bool, i32)> {
        s.doc.guides.iter().map(|g| (g.horizontal, g.pos_px)).collect()
    }

    fn px(value: f64) -> Length {
        Length { value, unit: LengthUnit::Px }
    }

    #[test]
    fn the_old_commands_keep_their_parameters_and_results() {
        let mut s = session(640, 480);
        assert_eq!(run_ok(&mut s, "view.addGuideH", json!({}))["guides"], 1);
        assert_eq!(run_ok(&mut s, "view.addGuideV", json!({}))["guides"], 2);
        assert_eq!(run_ok(&mut s, "view.addGuideV", json!({"pos": 400}))["guides"], 3);
        assert_eq!(old(&s), [(true, 240), (false, 320), (false, 400)]);
        assert_eq!(run_ok(&mut s, "view.addGuideH", json!({"pos": "25%"}))["position"], 120.0);
        assert_eq!(run_ok(&mut s, "view.clearGuides", json!({}))["guides"], 0);
        assert!(s.doc.guides.is_empty() && s.v5.layout.content.guides.is_empty());
        assert!(run_err(&mut s, "view.addGuideH", json!({"pos": [1]})).contains("pos"));
    }

    #[test]
    fn guides_have_fractional_positions_and_an_undo_step() {
        let mut s = session(640, 480);
        s.doc.ppi = 100;
        let r = run_ok(&mut s, "view.newGuide", json!({"orientation": "horizontal", "position": "1.28125 in", "color": "#ff0080"}));
        assert_eq!(r["position"], 128.125);
        assert_eq!(r["color"], json!([255, 0, 128]));
        assert_eq!(old(&s), [(true, 128)]);
        run_ok(&mut s, "view.moveGuide", json!({"id": 1, "delta": 0.25}));
        assert_eq!(positions(&s, true), [128.375]);
        assert_eq!(s.past.len(), 2);
        let after = s.v5.layout.clone();
        undo(&mut s);
        assert_eq!(positions(&s, true), [128.125]);
        undo(&mut s);
        assert!(s.doc.guides.is_empty() && s.v5.layout.content.guides.is_empty());
        assert_eq!(after.content.guides.len(), 1);
        // The ruler origin is the zero point of `position`.
        run_ok(&mut s, "view.rulerSettings", json!({"originX": 50}));
        assert_eq!(run_ok(&mut s, "view.newGuide", json!({"position": 10}))["position"], 60.0);
        assert_eq!(run_ok(&mut s, "view.newGuide", json!({"position": "100%"}))["position"], 690.0);
    }

    #[test]
    fn locked_and_hidden_guides_have_the_expected_limits() {
        let mut s = session(100, 100);
        for pos in [10, 20, 30] {
            run_ok(&mut s, "view.addGuideV", json!({"pos": pos}));
        }
        run_ok(&mut s, "view.editGuide", json!({"id": 2, "locked": true}));
        run_ok(&mut s, "view.editGuide", json!({"ids": [3], "hidden": true}));
        assert_eq!(old(&s), [(false, 10), (false, 20)], "a hidden guide is not in the list for the canvas");
        let steps = s.past.len();
        assert!(run_err(&mut s, "view.moveGuide", json!({"id": 2, "position": 5})).contains("locked"));
        assert!(run_err(&mut s, "view.deleteGuide", json!({"ids": [1, 2]})).contains("locked"));
        assert!(run_err(&mut s, "view.moveGuide", json!({"id": 9, "position": 5})).contains("9"));
        assert!(run_err(&mut s, "view.moveGuide", json!({"id": 1})).contains("position"));
        assert!(run_err(&mut s, "view.moveGuide", json!({})).contains("`id`"));
        assert!(run_err(&mut s, "view.editGuide", json!({"id": 1})).contains("Missing"));
        assert_eq!(s.past.len(), steps, "an error adds no undo step");
        assert_eq!(run_ok(&mut s, "view.lockGuides", json!({}))["locked"], true);
        assert!(run_err(&mut s, "view.deleteGuide", json!({"id": 1})).contains("view.lockGuides"));
        assert_eq!(run_ok(&mut s, "view.lockGuides", json!({}))["locked"], false);
        assert_eq!(run_ok(&mut s, "view.deleteGuide", json!({"id": 1}))["guides"], 2);
        assert_eq!(run_ok(&mut s, "view.clearGuides", json!({"keepLocked": true}))["guides"], 1);
        assert_eq!(run_ok(&mut s, "view.listGuides", json!({}))["items"][0]["id"], 2);
    }

    #[test]
    fn changes_of_the_old_list_are_accepted() {
        let mut s = session(500, 500);
        run_ok(&mut s, "view.newGuide", json!({"position": 100.5, "color": "#112233"}));
        run_ok(&mut s, "view.newGuide", json!({"position": 200}));
        run_ok(&mut s, "view.newGuide", json!({"position": 300}));
        run_ok(&mut s, "view.editGuide", json!({"id": 2, "hidden": true}));
        // Old code moves one guide.
        s.doc.guides[1].pos_px = 333;
        let g = current(&s.v5.layout.content, &s.doc);
        assert_eq!(g.iter().map(|g| (g.id, g.pos)).collect::<Vec<_>>(), [(1, 100.5), (2, 200.0), (3, 333.0)]);
        // Old code adds two guides and removes one.
        s.doc.guides.remove(1);
        s.doc.guides.push(OldGuide { horizontal: true, pos_px: 7 });
        s.doc.guides.push(OldGuide { horizontal: true, pos_px: 7 });
        s.doc.guides.push(OldGuide { horizontal: false, pos_px: 8 });
        sync(&mut s);
        let g = &s.v5.layout.content.guides;
        assert_eq!(
            g.iter().map(|g| (g.id, g.horizontal, g.pos)).collect::<Vec<_>>(),
            [(1, false, 100.5), (2, false, 200.0), (4, true, 7.0), (5, true, 7.0), (6, false, 8.0)]
        );
        assert_eq!(g[0].color, Some([0x11, 0x22, 0x33]), "a known guide keeps its properties");
        assert!(matches!(current(&s.v5.layout.content, &s.doc), Cow::Borrowed(_)));
        s.doc.guides.clear();
        sync(&mut s);
        assert_eq!(s.v5.layout.content.guides.iter().map(|g| g.id).collect::<Vec<_>>(), [2], "hidden guides stay");
    }

    #[test]
    fn layout_sums_are_exact() {
        for (extent, count, gutter, before, after) in
            [(1920.0, 12, 20.0, 0.0, 0.0), (1000.0, 7, 13.3, 21.0, 40.5), (333.0, 1, 50.0, 10.0, 0.0), (375.0, 4, 16.0, 16.0, 16.0)]
        {
            let cells = Cells { count, size: None, gutter: px(gutter) };
            let a = axis_layout(extent, 72, &cells, (px(before), px(after)), false, false, ("column", "columns")).unwrap();
            assert_eq!(a.cells.len(), count as usize);
            let widths: f64 = a.cells.iter().map(|c| c.1 - c.0).sum();
            let gutters: f64 = a.cells.windows(2).map(|w| w[1].0 - w[0].1).sum();
            assert!((widths + gutters + before + after - extent).abs() < 1e-9);
            assert!((a.cells[0].0 - before).abs() < 1e-9 && (a.cells.last().unwrap().1 - (extent - after)).abs() < 1e-9);
            let first = a.cells[0].1 - a.cells[0].0;
            assert!(a.cells.iter().all(|c| (c.1 - c.0 - first).abs() < 1e-9), "all columns have the same width");
        }
        // 12 columns of 1920 pixels with gutters of 20 pixels: (1920 - 11 * 20) / 12.
        let cells = Cells { count: 12, size: None, gutter: px(20.0) };
        let a = axis_layout(1920.0, 72, &cells, (px(0.0), px(0.0)), false, false, ("column", "columns")).unwrap();
        assert!((a.cells[0].1 - 1700.0 / 12.0).abs() < 1e-12);
        assert_eq!(a.lines.len(), 24);
        let whole = axis_layout(1920.0, 72, &cells, (px(0.0), px(0.0)), false, true, ("column", "columns")).unwrap();
        assert!(whole.lines.iter().zip(&a.lines).all(|(w, e)| w.fract() == 0.0 && (w - e).abs() <= 0.5));
    }

    #[test]
    fn fixed_columns_fill_the_space_or_sit_in_the_center() {
        let zero = (px(0.0), px(0.0));
        let fixed = |count, size, gutter| Cells { count, size: Some(px(size)), gutter: px(gutter) };
        let run = |c: Cells, center| axis_layout(1000.0, 72, &c, zero, center, false, ("column", "columns"));
        // (1000 + 20) / (100 + 20) = 8.5
        let a = run(fixed(0, 100.0, 20.0), false).unwrap();
        assert_eq!((a.cells.len(), a.cells[7]), (8, (840.0, 940.0)));
        let a = run(fixed(3, 200.0, 50.0), true).unwrap();
        assert_eq!(a.cells, [(150.0, 350.0), (400.0, 600.0), (650.0, 850.0)]);
        // Without gutters, each inner edge has one guide.
        let a = run(fixed(4, 250.0, 0.0), false).unwrap();
        assert_eq!(a.lines, [0.0, 250.0, 500.0, 750.0, 1000.0]);
        // Three thirds fit although a third has no exact binary value.
        assert_eq!(run(fixed(0, 1000.0 / 3.0, 0.0), false).unwrap().cells.len(), 3);
        assert!(run(fixed(9, 100.0, 20.0), false).unwrap_err().contains("need 1060 pixels"));
        assert!(run(fixed(0, 2000.0, 0.0), false).unwrap_err().contains("leave 1000 pixels"));
        assert!(run(Cells { count: 30, size: None, gutter: px(50.0) }, false).unwrap_err().contains("no space"));
        assert!(run(fixed(2, -5.0, 0.0), false).is_err());
        assert!(run(Cells { count: 2, size: None, gutter: px(-1.0) }, false).is_err());
    }

    #[test]
    fn the_layout_command_adds_columns_rows_and_margins() {
        let mut s = session(1000, 500);
        let r = run_ok(
            &mut s,
            "view.newGuideLayout",
            json!({"columns": 2, "columnGutter": 100, "rows": 2, "rowGutter": "10%", "marginLeft": 50, "marginRight": 50, "color": "#ff0000"}),
        );
        assert_eq!(positions(&s, false), [50.0, 450.0, 550.0, 950.0]);
        assert_eq!(positions(&s, true), [0.0, 225.0, 275.0, 500.0]);
        assert_eq!(r["layouts"][0]["columns"], json!([[50.0, 450.0], [550.0, 950.0]]));
        assert_eq!(r["added"], 8);
        assert_eq!(s.past.len(), 1, "a layout is one undo step");
        let r = run_ok(&mut s, "view.newGuideLayout", json!({"preset": "12 column", "clear": true}));
        assert_eq!((r["removed"].as_u64(), r["guides"].as_u64()), (Some(8), Some(24)));
        // Negative margins give guides for the bleed.
        let r = run_ok(&mut s, "view.newGuideLayout", json!({"columns": 0, "marginLeft": -9, "marginBottom": -9, "clear": true}));
        assert_eq!(r["guides"], 2);
        assert_eq!((positions(&s, false), positions(&s, true)), (vec![-9.0], vec![509.0]));
        // Without parameters, the layout has 8 columns.
        assert_eq!(run_ok(&mut s, "view.newGuideLayout", json!({"clear": true}))["added"], 16);
        // A width without a number gives as many columns as fit.
        let r = run_ok(&mut s, "view.newGuideLayout", json!({"columnWidth": 230, "clear": true}));
        assert_eq!(r["layouts"][0]["columns"].as_array().unwrap().len(), 4);
        assert!(run_err(&mut s, "view.newGuideLayout", json!({"columns": 0, "rows": 0})).contains("no columns"));
        assert!(run_err(&mut s, "view.newGuideLayout", json!({"target": "allArtboards"})).contains("no artboard"));
        assert!(run_err(&mut s, "view.newGuideLayout", json!({"columns": 5000})).contains("columns"));
    }

    #[test]
    fn presets_can_be_saved_used_and_deleted() {
        let mut s = session(1000, 500);
        s.doc.ppi = 254;
        let r =
            run_ok(&mut s, "view.saveGuidePreset", json!({"name": "Größe 3", "columns": 3, "columnGutter": "5 mm", "marginTop": 2, "unit": "mm"}));
        assert_eq!(r["replaced"], false);
        assert!(s.past.is_empty());
        let r = run_ok(&mut s, "view.newGuideLayout", json!({"savedPreset": "Größe 3"}));
        assert_eq!(r["layouts"][0]["columns"].as_array().unwrap().len(), 3);
        assert_eq!(positions(&s, true), [20.0]);
        assert!((positions(&s, false)[1] - 300.0).abs() < 1e-9);
        let r = run_ok(&mut s, "view.listGuidePresets", json!({}));
        assert_eq!((r["count"].as_u64(), r["presets"][4]["name"].as_str()), (Some(5), Some("Größe 3")));
        assert_eq!(r["presets"][4]["columns"]["gutter"], "5 mm");
        assert!(run_err(&mut s, "view.saveGuidePreset", json!({"name": "12 column"})).contains("built-in"));
        assert!(run_err(&mut s, "view.saveGuidePreset", json!({"name": " "})).contains("name"));
        assert!(run_err(&mut s, "view.newGuideLayout", json!({"savedPreset": "x"})).contains("\"x\""));
        run_ok(&mut s, "view.deleteGuidePreset", json!({"name": "Größe 3"}));
        assert!(run_err(&mut s, "view.deleteGuidePreset", json!({"name": "Größe 3"})).contains("no saved"));
    }

    #[test]
    fn guides_from_layers_use_edges_and_centers() {
        let mut s = session(300, 200);
        let a = add_box(&mut s, "a", IRect::new(10, 20, 100, 50), 0);
        let b = add_box(&mut s, "b", IRect::new(110, 20, 31, 50), 0);
        let r = run_ok(&mut s, "view.newGuidesFromShape", json!({"ids": [a, b]}));
        assert_eq!((r["layers"].as_u64(), r["added"].as_u64()), (Some(2), Some(5)), "the common edges have one guide");
        assert_eq!(positions(&s, false), [10.0, 110.0, 141.0]);
        assert_eq!(positions(&s, true), [20.0, 70.0]);
        run_ok(&mut s, "view.clearGuides", json!({}));
        run_ok(&mut s, "view.newGuidesFromShape", json!({"id": b, "edges": false, "centers": true}));
        assert_eq!((positions(&s, false), positions(&s, true)), (vec![125.5], vec![45.0]));
        let empty = add_group(&mut s, "empty", 0);
        assert!(run_err(&mut s, "view.newGuidesFromShape", json!({"id": empty})).contains("no visible pixels"));
    }

    #[test]
    fn many_guides_stay_fast_and_have_a_limit() {
        let mut s = session(1000, 1000);
        s.doc.guides = (0..MAX_GUIDES as i32 + 5).map(|i| OldGuide { horizontal: i % 2 == 0, pos_px: i }).collect();
        sync(&mut s);
        assert_eq!(s.v5.layout.content.guides.len(), MAX_GUIDES);
        assert!(run_err(&mut s, "view.addGuideH", json!({})).contains("at most"));
        let ids: BTreeSet<u32> = s.v5.layout.content.guides.iter().map(|g| g.id).collect();
        assert_eq!(ids.len(), MAX_GUIDES);
    }
}
