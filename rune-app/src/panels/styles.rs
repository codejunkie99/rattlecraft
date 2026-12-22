//! The Styles panel: layer styles as small pictures. A press gives the style to the chosen layers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::compositor::{commands::PRESETS, composite_output, style::LayerStyle};
use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use serde_json::{Value, json};

use super::{W, layers};
use crate::app::AppState;
use crate::dialogs::layer_style;
use crate::render;
use crate::scenes::Scene;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

/// The side of a picture and the number of pictures in one line.
const TILE: f32 = 59.0;
const COLUMNS: usize = 4;
const SAMPLE: u32 = 53;

#[derive(Default)]
pub struct State {
    /// The styles of the person: name and style as JSON.
    own: Vec<(String, Value)>,
    chosen: Option<usize>,
    /// Finished pictures. The key is the text of the style.
    pictures: RefCell<HashMap<String, Pixels>>,
}

/// Draws a style on a small sample shape with the compositor of the document.
fn picture(st: &AppState, key: &str, id: &str, params: &Value) -> Pixels {
    let mut cache = st.panels.styles.pictures.borrow_mut();
    if let Some(px) = cache.get(key) {
        return px.clone();
    }
    let mut s = StudioSession::new_blank("", SAMPLE, SAMPLE, Rgba8::new(216, 216, 216, 255));
    // The sample is a gray square on a light background, so that shadows and glows have space.
    let _ = s.dispatch("layer.new.layer", &json!({}));
    let at = s.active_layer_idx();
    if let Some(l) = s.doc.layers.get_mut(at) {
        for y in 14..SAMPLE - 14 {
            for x in 14..SAMPLE - 14 {
                l.pixels.set_pixel(x, y, Rgba8::new(140, 140, 140, 255));
            }
        }
    }
    let _ = s.dispatch(id, params);
    let px = render::surface_pixels(&composite_output(&s));
    cache.insert(key.to_string(), px.clone());
    px
}

// ---- Actions ----

fn apply(st: &mut AppState, id: &str, mut params: Value) {
    params["layers"] = json!(layers::selection(st));
    st.run(id, params);
}

/// Keeps the style of the active layer in the list.
fn save(st: &mut AppState) {
    let Some(l) = st.active_layer() else { return };
    if !layer_style::has_effects(st.session(), l) {
        st.info("The layer has no effects. Add a layer style first.");
        return;
    }
    match serde_json::to_value(layer_style::style_of(st.session(), l)) {
        Ok(v) => {
            let o = &mut st.panels.styles;
            o.own.push((format!("Style {}", o.own.len() + 1), v));
            o.chosen = Some(o.own.len() - 1);
        }
        Err(e) => st.error(format!("Cannot save the style: {e}.")),
    }
}

fn delete(st: &mut AppState, i: usize) {
    let o = &mut st.panels.styles;
    if i < o.own.len() {
        o.own.remove(i);
        o.chosen = None;
    }
}

fn rename(st: &mut AppState, i: usize) {
    let Some(old) = st.panels.styles.own.get(i).map(|s| s.0.clone()) else { return };
    st.begin_typing(&format!("sty-name-{i}"), &old, move |st, text| {
        if let Some(s) = st.panels.styles.own.get_mut(i).filter(|_| !text.trim().is_empty()) {
            s.0 = text.trim().to_string();
        }
    });
}

/// One entry of a list of styles. The engine type checks the values before the panel keeps them.
fn entry(v: &Value) -> Result<(String, Value), String> {
    let (Some(name), Some(style)) = (v.get("name").and_then(Value::as_str), v.get("style")) else {
        return Err("a style needs the fields `name` and `style`".into());
    };
    serde_json::from_value::<LayerStyle>(style.clone()).map_err(|e| format!("the style “{name}” is not valid: {e}"))?;
    Ok((name.to_string(), style.clone()))
}

impl State {
    /// The styles of the person, for the settings and for a file: a list of objects with `name` and `style`.
    pub fn to_json(&self) -> Value {
        self.own.iter().map(|(name, style)| json!({"name": name, "style": style})).collect()
    }

    /// Reads the styles from the settings. An entry that is not valid does not stop the others.
    pub fn load(&mut self, v: &Value) {
        self.own = v.as_array().into_iter().flatten().filter_map(|v| entry(v).ok()).collect();
        self.chosen = None;
    }
}

/// Reads a style file. A wrong entry stops the import.
fn read(st: &mut AppState, text: &str) -> Result<usize, String> {
    let list: Vec<Value> = serde_json::from_str(text).map_err(|e| format!("the file is not a style file: {e}"))?;
    let new = list.iter().map(entry).collect::<Result<Vec<_>, _>>()?;
    let n = new.len();
    st.panels.styles.own.extend(new);
    Ok(n)
}

fn write(st: &AppState) -> Result<String, String> {
    serde_json::to_string_pretty(&st.panels.styles.to_json()).map_err(|e| e.to_string())
}

fn import_file(st: &mut AppState, path: PathBuf) {
    let text = st.session().io.read_to_string(&path);
    match text.and_then(|t| read(st, &t)) {
        Ok(1) => st.info("Imported 1 style."),
        Ok(n) => st.info(format!("Imported {n} styles.")),
        Err(e) => st.error(format!("Cannot import: {}.", e.trim_end_matches('.'))),
    }
}

fn export_file(st: &mut AppState, mut path: PathBuf) {
    if path.extension().is_none() {
        path.set_extension("json");
    }
    match write(st).and_then(|t| st.session().io.write(&path, t.as_bytes())) {
        Ok(p) => st.info(format!("Saved {}", p.display())),
        Err(e) => st.error(format!("Cannot export: {}.", e.trim_end_matches('.'))),
    }
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    let any = !ui.s.panels.styles.own.is_empty();
    let layer = ui.s.active_layer().is_some();
    let add = ui.icon_btn_sm("sty-save", &icons::PLUS, "Save the style of the layer", Look::enabled(layer));
    let export = ui.icon_btn_sm("sty-export", &icons::EXPORT, "Export your styles", Look::enabled(any));
    Some(
        row()
            .gap(2.0)
            .items_center()
            .child(if layer { add.on_press(save) } else { add })
            .child(ui.icon_btn_sm("sty-import", &icons::IMPORT, "Import styles", Look::Idle).on_press(|st: &mut AppState, tx: &mut Tx| {
                st.commit_typing();
                st.pick_file(import_file);
                st.flush(tx);
            }))
            .child(if any {
                export.on_press(|st: &mut AppState, tx: &mut Tx| {
                    st.commit_typing();
                    crate::dialogs::path::ask_new(st, "styles", "Styles", "json", Box::new(export_file));
                    st.flush(tx);
                })
            } else {
                export
            }),
    )
}

fn tile(ui: &Ui, key: String, px: &Pixels, on: bool, name: &str) -> El {
    let t = ui.t;
    let e = el().key(key).role("button").help(name.to_string()).size(TILE, TILE).radius(size::R_BUTTON).hover(t.hover).hit();
    let e = if on { e.border(2.0, t.accent) } else { e.border(1.0, t.line_strong) };
    let picture = el().absolute(3.0, 3.0).size(TILE - 6.0, TILE - 6.0).radius(3.0).clip_rounded(3.0).inert();
    e.child(picture.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill)))
}

fn grid(tiles: Vec<El>) -> El {
    let gap = (W - COLUMNS as f32 * TILE) / (COLUMNS - 1) as f32;
    let mut out = col().w(W).gap(gap);
    let mut line = row().gap(gap);
    let mut n = 0;
    for t in tiles {
        line = line.child(t);
        n += 1;
        if n == COLUMNS {
            out = out.child(std::mem::replace(&mut line, row().gap(gap)));
            n = 0;
        }
    }
    if n > 0 { out.child(line) } else { out }
}

pub fn view(ui: &Ui) -> El {
    let st = ui.s;
    let o = &st.panels.styles;
    let built_in = PRESETS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let px = picture(st, name, "layer.layerStyle.applyPreset", &json!({"name": name}));
            tile(ui, format!("sty-{i}"), &px, false, name).on_press(move |st: &mut AppState| {
                if let Some(name) = PRESETS.get(i) {
                    apply(st, "layer.layerStyle.applyPreset", json!({"name": name}));
                }
            })
        })
        .collect();
    let out = col().w(W).gap(8.0).child(ui.section("Built-in styles")).child(grid(built_in)).child(ui.section("Your styles"));
    if o.own.is_empty() {
        let add = ui.btn("sty-first", "Save style of the layer", Button::Secondary).on_press(save);
        return out.child(ui.paragraph("Save the effects of a layer here to use them again on other layers.", W)).child(row().w(W).child(add));
    }
    let own = o
        .own
        .iter()
        .enumerate()
        .map(|(i, (name, style))| {
            let px = picture(st, &style.to_string(), "layer.layerStyle.set", &json!({"style": style}));
            tile(ui, format!("sty-own-{i}"), &px, o.chosen == Some(i), name).on_press(move |st: &mut AppState| {
                st.commit_typing();
                st.panels.styles.chosen = Some(i);
                if let Some(style) = st.panels.styles.own.get(i).map(|s| s.1.clone()) {
                    apply(st, "layer.layerStyle.set", json!({"style": style}));
                }
            })
        })
        .collect();
    let out = out.child(grid(own));
    let Some((i, (name, _))) = o.chosen.and_then(|i| Some((i, o.own.get(i)?))) else { return out };
    if ui.is_typing(&format!("sty-name-{i}")) {
        return out.child(ui.input("typing-input", &st.controls.typing_edit.0, "Name", W, |st: &mut AppState| &mut st.controls.typing_edit.0));
    }
    out.child(
        row()
            .w(W)
            .h(28.0)
            .gap(4.0)
            .items_center()
            .child(row().grow(1.0).child(text(measure::fit(name, W - 60.0, 12.0, 450.0)).font(TY).color(ui.t.text)))
            .child(ui.icon_btn_sm("sty-rename", &icons::PENCIL, "Rename the style", Look::Idle).on_press(move |st: &mut AppState| rename(st, i)))
            .child(ui.icon_btn_sm("sty-delete", &icons::TRASH, "Delete the style", Look::Idle).on_press(move |st: &mut AppState| delete(st, i))),
    )
}

const SCENES: &[Scene] = &[
    ("styles", |s| s.panel = Some(super::Panel::Styles)),
    ("styles_own", |s| {
        s.panel = Some(super::Panel::Styles);
        s.select_layer(5);
        save(s);
    }),
];

pub fn scenes() -> Vec<Scene> {
    SCENES.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_style_can_be_saved_written_read_and_deleted() {
        let mut st = AppState::new(true);
        st.select_layer(5);
        save(&mut st);
        assert_eq!(st.panels.styles.own.len(), 1);
        let text = write(&st).expect("text");
        assert_eq!(read(&mut st, &text), Ok(1));
        assert_eq!(st.panels.styles.own.len(), 2);
        assert_eq!(st.panels.styles.own[0].1, st.panels.styles.own[1].1);
        delete(&mut st, 0);
        delete(&mut st, 9);
        assert_eq!(st.panels.styles.own.len(), 1);
        assert!(read(&mut st, "[{\"name\": \"x\"}]").is_err());
        assert!(read(&mut st, "no list").is_err());
        // The settings keep the styles, and a wrong entry does not remove the others.
        let mut kept = st.panels.styles.to_json();
        kept.as_array_mut().expect("a list").push(json!({"name": 1}));
        let mut new = State::default();
        new.load(&kept);
        assert_eq!(new.own, st.panels.styles.own);
    }

    #[test]
    fn a_built_in_style_changes_the_layer_in_one_step() {
        let mut st = AppState::new(true);
        st.select_layer(3);
        let steps = st.session().past.len();
        apply(&mut st, "layer.layerStyle.applyPreset", json!({"name": PRESETS[0]}));
        assert_eq!(st.session().past.len(), steps + 1);
        let l = st.active_layer().expect("a layer");
        assert!(layer_style::has_effects(st.session(), l));
    }
}
