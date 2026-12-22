//! The Filter Gallery workspace: artistic filters with preview tiles, and a stack of effects.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5;
use rattlecraft_engine::studio5::filters::gallery::FILTERS;
use rattlecraft_engine::studio5::filters::gallery::stack::{self, GalleryStack, MAX_ENTRIES, StackEntry};
use rattlecraft_engine::studio5::filters::registry::{FilterContext, FilterSpec, ParamKind, ParamSpec, Unit};
use rune::{Color, El, Pixels, col, el, row, text};
use serde_json::{Value, json};

use super::workspace::{self as ws, DragSize, INNER, Live, Source, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::render;
use crate::ui::tokens::{TY, TY_SMALL, size};
use crate::ui::{Bar, Edit, Look, Num, Ui, icons, measure};

/// Three tiles in one line.
const TILE: f32 = (INNER - 16.0) / 3.0;
const TILE_H: f32 = 58.0;

/// The categories in the order of the engine.
static CATEGORIES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut list = Vec::new();
    for f in FILTERS {
        if !list.contains(&f.category) {
            list.push(f.category);
        }
    }
    list
});

/// The name of a filter in the gallery. In a menu, the label also has the sign for a window.
fn name_of(label: &str) -> &str {
    label.trim_end_matches('…')
}

pub struct FilterGallery {
    src: Source,
    /// The first entry runs first. The list shows the last entry at the top.
    stack: GalleryStack,
    selected: usize,
    category: usize,
    /// A small part of the picture for the tiles, and the tiles that are ready.
    sample: Surface,
    tiles: RefCell<HashMap<&'static str, Pixels>>,
    colors: [rattlecraft_engine::color::Rgba8; 2],
    live: Live,
    drag: DragSize,
}

pub fn open(st: &mut AppState) {
    ws::start(st, |st| {
        let src = Source::of(st)?;
        let s = st.session();
        // Two times the size of a tile is sharp on each screen.
        let sample = ws::reduced(&src.px, (TILE * 2.0) as u32);
        let mut d = FilterGallery {
            stack: GalleryStack::default(),
            selected: 0,
            category: 0,
            sample,
            tiles: RefCell::default(),
            colors: [s.foreground, s.background],
            live: Live::default(),
            drag: DragSize::new(src.long_side()),
            src,
        };
        d.refresh(st, Edit::End);
        Ok(d)
    });
}

fn with(st: &mut AppState, f: impl FnOnce(&mut FilterGallery, &mut AppState)) {
    st.with_dialog::<FilterGallery>(f);
}

fn spec(id: &str) -> Option<&'static FilterSpec> {
    FILTERS.iter().find(|f| f.id == id)
}

/// The value of a parameter: from the entry, or the default value.
fn value(e: &StackEntry, p: &ParamSpec) -> Value {
    if let Some(v) = e.values.get(p.key) {
        return v.clone();
    }
    match p.kind {
        ParamKind::Int { default, .. } => json!(default),
        ParamKind::Float { default, .. } => json!(default),
        ParamKind::Bool { default } => json!(default),
        ParamKind::Choice { options, default } => json!(options.get(default).copied().unwrap_or("")),
        _ => Value::Null,
    }
}

/// "roughEdges" gives "Rough edges".
fn words(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

impl FilterGallery {
    fn context(&self) -> FilterContext<'static> {
        FilterContext { foreground: self.colors[0], background: self.colors[1], ..FilterContext::default() }
    }

    fn entry(&self) -> Option<&StackEntry> {
        self.stack.entries.get(self.selected)
    }

    fn is_visible(&self) -> bool {
        self.stack.entries.iter().any(|e| e.visible)
    }

    /// Calculates the picture for the canvas.
    fn refresh(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin || !self.live.due(phase) {
            return;
        }
        if !self.is_visible() {
            st.preview_cancel();
            return;
        }
        let side = if phase == Edit::End { self.src.long_side() } else { self.drag.side() };
        let (px, stack, cx) = (&self.src.px, &self.stack, self.context());
        let out = self.live.time(|| {
            let small = ws::reduced(px, side);
            let scale = small.w as f32 / px.w.max(1) as f32;
            stack.render_scaled(&small, &cx, scale).map(|s| ws::resized(&s, px.w, px.h))
        });
        if phase == Edit::Change {
            self.drag.adapt(self.live.cost());
        }
        match out {
            Ok(px) => self.src.show(st, px),
            Err(e) => st.error(format!("The filter did not run. {e}.")),
        }
    }

    /// A press on a tile. It changes the selected effect, or adds the first one.
    fn choose(&mut self, st: &mut AppState, id: &'static str) {
        match self.stack.entries.get_mut(self.selected) {
            Some(e) if e.id != id => *e = StackEntry { visible: e.visible, ..StackEntry::new(id) },
            Some(_) => return,
            None => self.stack.entries.push(StackEntry::new(id)),
        }
        self.refresh(st, Edit::End);
    }

    /// Adds a copy of the selected effect above it. The next press on a tile changes it.
    fn add(&mut self, st: &mut AppState) {
        if self.stack.entries.len() >= MAX_ENTRIES {
            st.info(format!("The gallery has at most {MAX_ENTRIES} effects."));
            return;
        }
        if let Some(e) = self.entry().cloned() {
            self.selected += 1;
            self.stack.entries.insert(self.selected, e);
            self.refresh(st, Edit::End);
        }
    }

    fn remove(&mut self, st: &mut AppState, i: usize) {
        if i < self.stack.entries.len() {
            self.stack.entries.remove(i);
            if self.selected > i || self.selected >= self.stack.entries.len() {
                self.selected = self.selected.saturating_sub(1);
            }
            self.refresh(st, Edit::End);
        }
    }

    /// Moves the selected effect. The list shows the last entry at the top, so "up" is the next index.
    fn shift(&mut self, st: &mut AppState, up: bool) {
        let to = if up { self.selected + 1 } else { self.selected.wrapping_sub(1) };
        if to < self.stack.entries.len() {
            self.stack.entries.swap(self.selected, to);
            self.selected = to;
            self.refresh(st, Edit::End);
        }
    }

    fn set(&mut self, st: &mut AppState, key: &'static str, v: Value, phase: Edit) {
        if phase == Edit::Begin {
            return;
        }
        if let Some(e) = self.stack.entries.get_mut(self.selected) {
            e.values.insert(key.into(), v);
            self.refresh(st, phase);
        }
    }

    fn tile(&self, f: &'static FilterSpec) -> Pixels {
        self.tiles
            .borrow_mut()
            .entry(f.id)
            .or_insert_with(|| {
                let one = GalleryStack { entries: vec![StackEntry::new(f.id)] };
                let scale = self.sample.w as f32 / self.src.px.w.max(1) as f32;
                // The structures of a filter are not visible at the real scale of a tile, so the tile shows them larger.
                let out = one.render_scaled(&self.sample, &self.context(), scale.max(0.4));
                render::surface_pixels(out.as_ref().unwrap_or(&self.sample))
            })
            .clone()
    }

    fn tiles(&self, ui: &Ui) -> El {
        let t = ui.t;
        let current = self.entry().map(|e| e.id.as_str());
        let name = CATEGORIES.get(self.category).copied().unwrap_or("");
        let list: Vec<_> = FILTERS.iter().filter(|f| f.category == name).collect();
        let mut out = col().w(INNER).gap(8.0);
        for line in list.chunks(3) {
            let mut r = row().w(INNER).gap(8.0);
            for &f in line {
                let on = current == Some(f.id);
                let ratio = self.sample.w as f32 / self.sample.h.max(1) as f32;
                // The picture covers the tile. The rest is cut.
                let (w, h) = if ratio > TILE / TILE_H { (TILE_H * ratio, TILE_H) } else { (TILE, TILE / ratio.max(0.01)) };
                let picture = el()
                    .absolute((TILE - w) * 0.5, (TILE_H - h) * 0.5)
                    .size(w, h)
                    .child(el().w_full().h_full().pixels_fit(&self.tile(f), rune::SurfaceFit::Fill));
                r = r.child(
                    col()
                        .key(format!("gallery-{}", f.id))
                        .role("radio")
                        .help(f.description.to_string())
                        .w(TILE)
                        .gap(4.0)
                        .hit()
                        .on_press(move |st: &mut AppState| with(st, |d, st| d.choose(st, f.id)))
                        .child(
                            el().size(TILE, TILE_H).radius(size::R_FIELD).clip_rounded(size::R_FIELD).fill(t.control).child(picture).child(
                                el().absolute(0.0, 0.0)
                                    .size(TILE, TILE_H)
                                    .radius(size::R_FIELD)
                                    .border(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.line }),
                            ),
                        )
                        .child(text(measure::fit(name_of(f.label), TILE, 11.0, 450.0)).font(TY_SMALL).color(if on { t.text } else { t.text2 })),
                );
            }
            out = out.child(r);
        }
        out
    }

    fn effects(&self, ui: &Ui) -> El {
        let t = ui.t;
        let n = self.stack.entries.len();
        let mut out = col().w(INNER).gap(2.0);
        for (i, e) in self.stack.entries.iter().enumerate().rev() {
            let on = i == self.selected;
            let name = spec(&e.id).map_or(e.id.as_str(), |f| name_of(f.label));
            let mut line = row()
                .key(format!("gallery-entry-{i}"))
                .role("option")
                .w(INNER)
                .h(32.0)
                .px(4.0)
                .gap(4.0)
                .items_center()
                .radius(size::R_BUTTON)
                .fill(if on { t.selection } else { Color::TRANSPARENT })
                .hit()
                .on_press(move |st: &mut AppState| {
                    with(st, |d, _| {
                        d.selected = i;
                        let category = d.entry().and_then(|e| spec(&e.id)).map(|f| f.category);
                        d.category = CATEGORIES.iter().position(|c| Some(*c) == category).unwrap_or(d.category);
                    });
                })
                .child(
                    ui.icon_btn_sm(
                        format!("gallery-eye-{i}"),
                        if e.visible { &icons::EYE } else { &icons::EYE_OFF },
                        if e.visible { "Hide the effect" } else { "Show the effect" },
                        Look::Idle,
                    )
                    .on_press(move |st: &mut AppState| {
                        with(st, |d, st| {
                            if let Some(e) = d.stack.entries.get_mut(i) {
                                e.visible ^= true;
                            }
                            d.refresh(st, Edit::End);
                        });
                    }),
                )
                .child(text(measure::fit(name, INNER - 120.0, 12.0, 450.0)).font(TY).color(if e.visible { t.text } else { t.text3 }))
                .child(ui.spacer());
            if on {
                line = line
                    .child(ws::small_btn(ui, "gallery-up", &icons::CHEVRON_UP, "Move the effect up", i + 1 < n, |st| {
                        with(st, |d, st| d.shift(st, true))
                    }))
                    .child(ws::small_btn(ui, "gallery-down", &icons::CHEVRON_DOWN, "Move the effect down", i > 0, |st| {
                        with(st, |d, st| d.shift(st, false))
                    }));
            }
            out = out.child(line);
        }
        out
    }

    fn controls(&self, ui: &Ui, e: &StackEntry) -> El {
        let mut out = ws::group_body();
        let Some(f) = spec(&e.id) else { return out };
        for p in f.params {
            let (key, id, name) = (p.key, format!("gallery-p-{}", p.key), p.label);
            let v = value(e, p);
            let unit = match p.unit {
                Unit::Pixels => "px",
                Unit::Percent => "%",
                Unit::Degrees => "°",
                Unit::None => "",
            };
            let number = |min: f32, max: f32, default: f32, whole: bool| {
                let n = Num::new(v.as_f64().unwrap_or(default as f64) as f32, min, max, unit);
                let n = if whole || max - min > 20.0 { n } else { n.step(0.1, 1) };
                ui.slider(&id, name, n, default, INNER, move |st, v, phase| {
                    let v = if whole { json!(v.round() as i32) } else { json!((v as f64 * 100.0).round() / 100.0) };
                    with(st, |d, st| d.set(st, key, v, phase));
                })
            };
            out = match p.kind {
                ParamKind::Int { min, max, default } => out.child(number(min as f32, max as f32, default as f32, true)),
                ParamKind::Float { min, max, default } => out.child(number(min, max, default, false)),
                ParamKind::Bool { default } => out.child(
                    ui.switch_row(id, name, v.as_bool().unwrap_or(default), move |st, on| with(st, |d, st| d.set(st, key, json!(on), Edit::End))),
                ),
                ParamKind::Choice { options, default } => {
                    let names: Vec<String> = options.iter().map(|o| words(o)).collect();
                    let names: Vec<&str> = names.iter().map(String::as_str).collect();
                    let current = options.iter().position(|o| Some(*o) == v.as_str()).unwrap_or(default);
                    out.child(ws::choice(ui, &id, name, &names, current, move |st, i| {
                        if let Some(o) = options.get(i) {
                            with(st, |d, st| d.set(st, key, json!(o), Edit::End));
                        }
                    }))
                }
                // Files and colors come from the document: the foreground and background color.
                _ => out,
            };
        }
        out
    }
}

impl Dialog for FilterGallery {
    fn title(&self, _st: &AppState) -> String {
        "Filter Gallery".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let mut out = col()
            .w(INNER)
            .child(ws::choice(ui, "gallery-category", "Category", &CATEGORIES, self.category, |st, i| with(st, |d, _| d.category = i)))
            .child(ui.gap(8.0))
            .child(self.tiles(ui))
            .child(ws::divider(ui))
            .child(
                row().w(INNER).h(28.0).items_center().justify_between().child(ui.section("Effects").w(120.0)).child(
                    row()
                        .gap(2.0)
                        .child(ws::small_btn(ui, "gallery-add", &icons::PLUS, "Add an effect", !self.stack.entries.is_empty(), |st| {
                            with(st, |d, st| d.add(st))
                        }))
                        .child(ws::small_btn(ui, "gallery-remove", &icons::TRASH, "Remove the selected effect", self.entry().is_some(), |st| {
                            with(st, |d, st| d.remove(st, d.selected));
                        })),
                ),
            );
        match self.entry() {
            Some(e) => {
                let name = spec(&e.id).map_or("Effect", |f| name_of(f.label));
                out = out.child(self.effects(ui)).child(ws::divider(ui)).child(ui.section(name)).child(self.controls(ui, e));
            }
            None => out = out.child(ui.paragraph("Select a filter above. You can put more than one effect on the picture.", INNER)),
        }
        out.child(ui.gap(16.0))
    }

    fn bar(&self, _ui: &Ui, bar: Bar) -> El {
        bar.title(&icons::STYLES, "Filter Gallery")
            .sep()
            .note("Select a filter, then change its values. The effects run from the bottom to the top.")
            .finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let comparing = ui.s.view.compare.is_some();
        Some(ui.icon_btn("gallery-compare", &icons::COMPARE, "Show before and after side by side", Look::on(comparing)).on_press(
            move |st: &mut AppState| {
                st.view.compare = if comparing { None } else { Some(0.5) };
            },
        ))
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        self.is_visible()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if !self.is_visible() {
            st.info("No effect is visible. Select a filter first.");
            return false;
        }
        let params = json!({"entries": self.stack.to_json()["entries"], "seed": 1});
        let done = if studio5::area_of(stack::COMMAND.id).is_some() {
            st.preview_commit(stack::COMMAND.id, &params).map(|_| ())
        } else {
            st.preview_cancel();
            stack::run_command(st.session_mut(), &params).map(|_| st.touch())
        };
        st.view.compare = None;
        done.map_err(|e| st.error(format!("The filter did not run. {e}."))).is_ok()
    }

    fn cancel(&mut self, st: &mut AppState) {
        st.view.compare = None;
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("filter_gallery", |st| {
            ws::flatten(st);
            open(st);
            with(st, |d, st| {
                if let Some(f) = FILTERS.first() {
                    d.choose(st, f.id);
                }
            });
        }),
        ("filter_gallery_stack", |st| {
            ws::flatten(st);
            open(st);
            with(st, |d, st| {
                d.category = CATEGORIES.len().saturating_sub(1);
                let last = CATEGORIES.last().copied().unwrap_or("");
                for f in FILTERS.iter().filter(|f| f.category == last).take(2) {
                    d.add(st);
                    d.choose(st, f.id);
                }
            });
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(st: &AppState) -> Vec<u8> {
        st.session().doc.layers[0].pixels.data.clone()
    }

    #[test]
    fn a_filter_is_visible_and_confirm_makes_one_undo_step() {
        let mut st = ws::picture();
        let (before, steps) = (pixels(&st), st.session().past.len());
        open(&mut st);
        assert_eq!(pixels(&st), before);
        with(&mut st, |d, st| {
            assert!(!d.can_confirm(st));
            d.choose(st, FILTERS[0].id);
        });
        let shown = pixels(&st);
        assert_ne!(shown, before);
        assert!(st.confirm_dialog());
        assert_eq!((pixels(&st) == shown, st.session().past.len()), (true, steps + 1));
        st.cmd("edit.undo");
        assert_eq!(pixels(&st), before);
    }

    #[test]
    fn cancel_keeps_the_document() {
        let mut st = ws::picture();
        let before = pixels(&st);
        open(&mut st);
        with(&mut st, |d, st| d.choose(st, FILTERS[3].id));
        assert!(st.cancel_dialog());
        assert_eq!(pixels(&st), before);
        assert!(!st.session().dirty);
    }

    #[test]
    fn the_stack_adds_moves_hides_and_removes_effects() {
        let mut st = ws::picture();
        open(&mut st);
        with(&mut st, |d, st| {
            d.add(st);
            assert!(d.stack.entries.is_empty(), "there is nothing to copy");
            d.choose(st, FILTERS[0].id);
            d.add(st);
            d.choose(st, FILTERS[1].id);
            let ids = |d: &FilterGallery| d.stack.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
            assert_eq!((ids(d), d.selected), (vec![FILTERS[0].id.to_string(), FILTERS[1].id.to_string()], 1));
            d.shift(st, true);
            assert_eq!(d.selected, 1, "the first line stays at the top");
            d.shift(st, false);
            assert_eq!((ids(d)[0].as_str(), d.selected), (FILTERS[1].id, 0));
            d.stack.entries.iter_mut().for_each(|e| e.visible = false);
            d.refresh(st, Edit::End);
            assert!(!d.can_confirm(st) && !st.preview_active());
            d.remove(st, 1);
            d.remove(st, 0);
            d.remove(st, 0);
            assert!(d.stack.entries.is_empty());
        });
    }

    #[test]
    fn each_filter_has_a_tile_and_controls_with_valid_values() {
        let mut st = ws::picture();
        open(&mut st);
        with(&mut st, |d, st| {
            for f in FILTERS {
                let _ = d.tile(f);
                d.stack.entries = vec![StackEntry::new(f.id)];
                for p in f.params {
                    let v = value(&d.stack.entries[0], p);
                    if !v.is_null() {
                        d.stack.entries[0].values.insert(p.key.into(), v);
                    }
                }
                assert!(d.stack.check().is_ok(), "{}", f.id);
            }
            d.stack.entries.clear();
            d.refresh(st, Edit::End);
            assert_eq!(d.tiles.borrow().len(), FILTERS.len());
        });
        assert_eq!(words("roughEdges"), "Rough edges");
    }

    #[test]
    fn small_and_unusual_documents_are_safe() {
        let mut st = AppState::new(true);
        st.add_doc(rattlecraft_engine::session::StudioSession::new_blank("One", 1, 1, rattlecraft_engine::color::Rgba8::white()));
        open(&mut st);
        with(&mut st, |d, st| d.choose(st, FILTERS[0].id));
        st.cancel_dialog();
        st.session_mut().doc.layers.clear();
        open(&mut st);
        assert!(st.dialog.is_none());
    }
}
