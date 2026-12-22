//! Artboards, guides, grids, snapping, alignment, notes and measurements.
//!
//! The state has three parts:
//! - [`Content`] belongs to the document. Undo restores it, and the project file has it.
//! - [`View`] has the settings of the canvas: the rulers and the grids.
//! - [`Prefs`] has the other settings of the application.
//!
//! The settings are not in the project file, and a change of them adds no undo step. They stay
//! when another document opens. Only the zero point of the rulers goes back to the corner.

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod align;
pub mod args;
pub mod artboards;
pub mod canvas;
pub mod drag;
pub mod export;
pub mod frames;
pub mod geom;
pub mod guides;
pub mod measure;
pub mod moves;
pub mod notes;
pub mod resample;
pub mod rulers;
pub mod snap;
pub mod units;

use artboards::Artboard;
use guides::{Guide, LayoutPreset};
use rulers::{Grid, PixelGrid, Rulers};

/// The part of the state that belongs to the document. Undo restores it, and the project file
/// stores it. The history finds changes of an area by a comparison of `save_chunks`, so each
/// value must have both properties or none of them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Content {
    pub artboards: Vec<Artboard>,
    pub guides: Vec<Guide>,
    pub next_guide_id: u32,
    pub guides_locked: bool,
    pub frames: Vec<frames::Frame>,
    pub notes: Vec<notes::Note>,
    pub next_note_id: u32,
    pub counts: Vec<measure::CountGroup>,
    pub active_count: usize,
    pub ruler: Option<measure::RulerLine>,
    pub measure_scale: measure::MeasureScale,
    /// The recorded measurements.
    pub log: Vec<measure::Record>,
    /// Layers whose mask does not move with the layer.
    pub unlinked_masks: BTreeSet<u32>,
    pub unlinked_vector_masks: BTreeSet<u32>,
}

/// Settings of the canvas. They are the choice of the user, not a part of the document: a change
/// adds no undo step.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct View {
    pub rulers: Rulers,
    pub grid: Grid,
    pub pixel_grid: PixelGrid,
}

/// Settings of the application.
#[derive(Clone, Debug)]
pub struct Prefs {
    pub guide_color: [u8; 3],
    pub guide_presets: Vec<LayoutPreset>,
    /// A layer that moves onto an artboard becomes a part of that artboard.
    pub auto_nest: bool,
    pub align: align::AlignOptions,
    pub snap: snap::SnapPrefs,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            guide_color: guides::DEFAULT_COLOR,
            guide_presets: Vec::new(),
            auto_nest: true,
            align: align::AlignOptions::default(),
            snap: snap::SnapPrefs::default(),
        }
    }
}

#[derive(Clone, Default)]
pub struct State {
    pub content: Content,
    pub view: View,
    pub prefs: Prefs,
}

impl State {
    /// The settings that belong to the person: units, grids, snapping, and the colors and the presets of the guides.
    pub fn save_application(&self) -> Value {
        json!({
            "unit": self.view.rulers.unit,
            "grid": self.view.grid,
            "pixelGrid": self.view.pixel_grid,
            "snap": self.prefs.snap,
            "autoNest": self.prefs.auto_nest,
            "guideColor": self.prefs.guide_color,
            "guidePresets": self.prefs.guide_presets,
        })
    }

    /// Reads the result of [`State::save_application`]. A value that is missing or wrong changes nothing.
    pub fn load_application(&mut self, v: &Value) {
        fn read<T: DeserializeOwned>(v: &Value, to: &mut T) {
            if let Ok(x) = serde_json::from_value(v.clone()) {
                *to = x;
            }
        }
        let (view, prefs) = (&mut self.view, &mut self.prefs);
        read(&v["unit"], &mut view.rulers.unit);
        read(&v["grid"], &mut view.grid);
        view.grid.subdivisions = view.grid.subdivisions.clamp(1, 100);
        read(&v["pixelGrid"], &mut view.pixel_grid);
        read(&v["snap"], &mut prefs.snap);
        read(&v["autoNest"], &mut prefs.auto_nest);
        read(&v["guideColor"], &mut prefs.guide_color);
        read(&v["guidePresets"], &mut prefs.guide_presets);
    }

    /// Gives this document the settings of the person from another document.
    pub fn copy_application(&mut self, from: &Self) {
        self.prefs = from.prefs.clone();
        (self.view.grid, self.view.pixel_grid, self.view.rulers.unit) = (from.view.grid, from.view.pixel_grid, from.view.rulers.unit);
    }
}

/// The data of the project file.
#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    version: u32,
    content: Content,
}

impl Default for Saved {
    fn default() -> Self {
        Self { version: VERSION, content: Content::default() }
    }
}

const VERSION: u32 = 1;

impl AreaState for State {
    fn on_document_replaced(&mut self, doc: &Document) {
        self.content = Content::default();
        self.content.guides = guides::current(&self.content, doc).into_owned();
        self.content.next_guide_id = self.content.guides.len() as u32 + 1;
        // The units and the grid are the choice of the user. The zero point belongs to the old document.
        self.view.rulers = Rulers { unit: self.view.rulers.unit, ..Rulers::default() };
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.content = snapshot.content.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let saved = Saved { version: VERSION, content: self.content.clone() };
        let Ok(data) = serde_json::to_vec(&saved) else { return Vec::new() };
        let mut chunks = vec![Chunk::new("state", data)];
        chunks.extend(frames::save_images(&self.content.frames));
        chunks
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        let Some(c) = chunks.iter().find(|c| c.name == "state") else { return Ok(()) };
        let mut saved: Saved = serde_json::from_slice(&c.data).map_err(|e| format!("The layout data is damaged: {e}"))?;
        if saved.version > VERSION {
            return Err(format!("The layout data has the version {}, but this program reads only {VERSION}", saved.version));
        }
        for f in &mut saved.content.frames {
            let name = format!("frame-{}", f.layer_id);
            if let Some(c) = chunks.iter().find(|c| c.name == name) {
                f.image = Some(Arc::new(frames::load_image(&c.data)?));
            }
        }
        clean(&mut saved);
        self.content = saved.content;
        Ok(())
    }
}

/// Removes values from a file that the commands never store: positions that are not finite or
/// too far away, double ids, and sizes of 0.
fn clean(saved: &mut Saved) {
    let limit = geom::MAX_POS as f64;
    let good = |v: f64| v.is_finite() && v.abs() <= limit;
    let c = &mut saved.content;
    let mut seen = BTreeSet::new();
    c.guides.retain(|g| good(g.pos) && g.id > 0 && seen.insert(g.id));
    c.guides.truncate(guides::MAX_GUIDES);
    // Without a guide the counter stays as it is, so that a project file gives back the same state.
    if let Some(top) = c.guides.iter().map(|g| g.id).max() {
        c.next_guide_id = c.next_guide_id.max(top.saturating_add(1));
    }
    let size = 1..=crate::rt_core::geom::MAX_DIM;
    seen.clear();
    c.artboards.retain(|a| size.contains(&a.rect.w) && size.contains(&a.rect.h) && seen.insert(a.layer_id));
    seen.clear();
    c.frames.retain(|f| {
        size.contains(&f.w) && size.contains(&f.h) && good(f.x) && good(f.y) && good(f.scale) && f.scale > 0.0 && seen.insert(f.layer_id)
    });
    seen.clear();
    c.notes = std::mem::take(&mut c.notes).into_iter().filter_map(notes::clean).filter(|n| n.id > 0 && seen.insert(n.id)).collect();
    if let Some(top) = c.notes.iter().map(|n| n.id).max() {
        c.next_note_id = c.next_note_id.max(top.saturating_add(1));
    }
    for g in &mut c.counts {
        g.marks.retain(|m| good(m.x) && good(m.y));
    }
    c.active_count = c.active_count.min(c.counts.len().saturating_sub(1));
    c.ruler = c.ruler.filter(|r| {
        let points = [Some(r.start), Some(r.end), r.arm];
        points.iter().flatten().all(|p| good(p.0) && good(p.1))
    });
}

/// The commands of one submodule.
struct Part {
    commands: &'static [CommandSpec],
    params: fn(&str) -> &'static [ParamSpec],
    run: fn(&mut StudioSession, &str, Params) -> Option<Result<Value, String>>,
}

const PARTS: &[Part] = &[
    Part { commands: artboards::COMMANDS, params: artboards::params, run: artboards::run },
    Part { commands: moves::COMMANDS, params: moves::params, run: moves::run },
    Part { commands: align::COMMANDS, params: align::params, run: align::run },
    Part { commands: guides::COMMANDS, params: guides::params, run: guides::run },
    Part { commands: rulers::COMMANDS, params: rulers::params, run: rulers::run },
    Part { commands: snap::COMMANDS, params: snap::params, run: snap::run },
    Part { commands: measure::COMMANDS, params: measure::params, run: measure::run },
    Part { commands: notes::COMMANDS, params: notes::params, run: notes::run },
    Part { commands: export::COMMANDS, params: export::params, run: export::run },
    Part { commands: frames::COMMANDS, params: frames::params, run: frames::run },
];

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "layout"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        static ALL: LazyLock<Vec<CommandSpec>> = LazyLock::new(|| PARTS.iter().flat_map(|p| p.commands).cloned().collect());
        &ALL
    }

    fn overrides(&self) -> &'static [&'static str] {
        guides::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        PARTS.iter().map(|p| (p.params)(id)).find(|s| !s.is_empty()).unwrap_or(&[])
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        PARTS.iter().find_map(|p| (p.run)(session, id, Params(params))).unwrap_or_else(|| Err(format!("Unknown command: {id}")))
    }
}

#[cfg(test)]
pub mod testkit;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;

    use super::geom::IRect;
    use super::testkit::*;
    use super::*;

    /// A session with something in each part of the state.
    fn full() -> StudioSession {
        let mut s = session(300, 200);
        let a = add_box(&mut s, "a", IRect::new(20, 20, 30, 20), 0);
        run_ok(&mut s, "layer.artboard.fromLayers", json!({"ids": [a], "background": "black", "name": "Tür"}));
        run_ok(&mut s, "view.newGuide", json!({"position": 12.25, "color": [1, 2, 3]}));
        run_ok(&mut s, "note.add", json!({"text": "ñ", "author": "Ana"}));
        run_ok(&mut s, "image.analysis.countAdd", json!({"points": [[1, 2], [3, 4]]}));
        run_ok(&mut s, "image.analysis.ruler", json!({"x1": 0, "y1": 0, "x2": 50, "y2": 0, "x3": 0, "y3": -9}));
        run_ok(&mut s, "image.analysis.scale", json!({"pixels": 10, "length": 1, "unit": "mm"}));
        run_ok(&mut s, "image.analysis.record", json!({}));
        run_ok(&mut s, "layer.frame.fromLayer", json!({"id": a, "shape": "ellipse"}));
        run_ok(&mut s, "view.gridSettings", json!({"spacing": 25, "subdivisions": 5}));
        s
    }

    fn text(s: &State) -> String {
        let saved = Saved { content: s.content.clone(), ..Saved::default() };
        serde_json::to_string(&saved).unwrap()
    }

    #[test]
    fn a_project_round_trip_keeps_everything() {
        let s = full();
        let old = &s.v5.layout;
        let mut new = State::default();
        new.load_chunks(&old.save_chunks()).unwrap();
        assert_eq!(text(&new), text(old));
        let image = |s: &State| s.content.frames[0].image.as_ref().unwrap().data.clone();
        assert_eq!(image(&new), image(old));
        assert_eq!(new.content.log[0].length, Some(5.0));
        // Other chunks and an empty list are not errors.
        State::default().load_chunks(&[]).unwrap();
        State::default().load_chunks(&[Chunk::new("later", vec![1, 2, 3])]).unwrap();
    }

    #[test]
    fn damaged_chunks_give_errors_and_wrong_values_go_away() {
        let good = full().v5.layout.save_chunks();
        for cut in [0, 1, 10, good[0].data.len() / 2, good[0].data.len() - 1] {
            let mut s = State::default();
            assert!(s.load_chunks(&[Chunk::new("state", good[0].data[..cut].to_vec())]).is_err());
            assert!(s.content.guides.is_empty(), "an error changes nothing");
        }
        let mut s = State::default();
        assert!(s.load_chunks(&[Chunk::new("state", b"{\"version\": 99}".to_vec())]).unwrap_err().contains("99"));
        let bad = json!({"content": {
            "guides": [{"id": 1, "pos": 1e300}, {"id": 2, "pos": 5}, {"id": 2, "pos": 6}, {"id": 0, "pos": 6}, {"id": 4294967295u32, "pos": 7}],
            "artboards": [{"layerId": 1, "rect": {"x": 0, "y": 0, "w": 0, "h": 5}}],
            "frames": [{"layerId": 1, "w": 4_000_000, "h": 1, "scale": 1}],
            "notes": [{"id": 1, "x": -1e9}, {"id": 3}],
            "counts": [{"marks": [{"x": 1e99, "y": 0}, {"x": 1, "y": 1}]}], "activeCount": 70,
            "ruler": {"start": [0, 0], "end": [1e200, 0]}
        }});
        s.load_chunks(&[Chunk::new("state", serde_json::to_vec(&bad).unwrap())]).unwrap();
        let c = &s.content;
        assert_eq!((c.guides.len(), c.artboards.len(), c.frames.len(), c.notes.len()), (2, 0, 0, 1));
        assert_eq!((c.counts[0].marks.len(), c.active_count, c.ruler, c.next_note_id), (1, 0, None, 4));
    }

    #[test]
    fn deleted_layers_leave_no_visible_artboard_or_frame() {
        let mut s = full();
        let board = s.v5.layout.content.artboards[0].layer_id;
        // Another command removes the layers without a message to this area.
        s.doc.layers.retain(|l| l.id == 1);
        s.doc.active_layer = 0;
        assert!(artboards::live(&s, &s.doc).is_empty());
        assert_eq!(run_ok(&mut s, "layer.frame.list", json!({}))["count"], 0);
        assert!(run_err(&mut s, "layer.artboard.rename", json!({"id": board, "name": "x"})).contains("no artboard"));
    }

    #[test]
    fn a_new_document_keeps_only_the_settings() {
        let mut s = full();
        run_ok(&mut s, "view.saveGuidePreset", json!({"name": "mine", "columns": 3}));
        let doc = Document::new(50, 50, crate::rt_core::color::Rgba8::white());
        s.v5.layout.on_document_replaced(&doc);
        let l = &s.v5.layout;
        assert!(l.content.artboards.is_empty() && l.content.notes.is_empty() && l.content.log.is_empty() && l.content.ruler.is_none());
        assert_eq!((l.view.grid.subdivisions, l.prefs.guide_presets.len()), (5, 1));
        assert_eq!(l.content.measure_scale, measure::MeasureScale::default());
    }

    #[test]
    fn settings_are_not_a_part_of_the_document() {
        let mut s = full();
        let (chunks, steps) = (s.v5.layout.save_chunks(), s.past.len());
        s.dirty = false;
        for (id, params) in [
            ("view.gridSettings", json!({"spacing": 31})),
            ("view.rulerSettings", json!({"unit": "mm", "originX": 7})),
            ("view.pixelGrid", json!({})),
            ("view.snapSettings", json!({"tolerance": 3})),
            ("view.saveGuidePreset", json!({"name": "mine", "columns": 3})),
            ("view.deleteGuidePreset", json!({"name": "mine"})),
        ] {
            run_ok(&mut s, id, params);
            assert!(s.v5.layout.save_chunks() == chunks, "{id} changed the project file");
            assert_eq!(s.past.len(), steps, "{id} added an undo step");
            assert!(!s.dirty, "{id} marked the document as changed");
        }
    }

    #[test]
    fn each_command_has_a_description_and_survives_wrong_values() {
        const MENUS: [&str; 10] = ["File", "Edit", "Image", "Layer", "Type", "Select", "Filter", "View", "Window", "Help"];
        let area = Module;
        let mut ids = HashSet::new();
        for c in area.commands() {
            assert!(ids.insert(c.id), "{} is there two times", c.id);
            assert!(MENUS.contains(&c.menu) && !c.label.is_empty() && !c.description.is_empty(), "{}", c.id);
            for p in area.params(c.id) {
                assert!(!p.label.is_empty(), "{} {}", c.id, p.key);
            }
        }
        let values =
            [json!(null), json!(-1), json!(1e300), json!("x"), json!(""), json!([]), json!([[]]), json!({}), json!(true), json!(4294967296u64)];
        let mut s = full();
        let (doc, layout) = (s.doc.clone(), s.v5.layout.clone());
        let mut call = |id: &str, p: Value| {
            // The result can be a value or an error, but never a panic.
            let _ = area.dispatch(&mut s, id, &p);
            // Each call starts from the same state, so that the canvas does not grow each time.
            (s.doc, s.v5.layout) = (doc.clone(), layout.clone());
            s.past.clear();
            s.future.clear();
        };
        for c in area.commands().iter().filter(|c| !c.id.starts_with("file.") && !c.id.contains("xport")) {
            call(c.id, json!({}));
            for p in area.params(c.id) {
                for v in &values {
                    call(c.id, json!({(p.key): v}));
                }
            }
        }
        assert!(Module.dispatch(&mut full(), "view.unknown", &json!({})).is_err());
    }
}
