//! The Adjustments panel: one tile for each adjustment layer, and looks as small pictures of the document.

use std::cell::RefCell;
use std::rc::Rc;

use rattlecraft_engine::studio5::adjust::presets;
use rune::{El, Icon, Pixels, SurfaceFit, col, el, row};
use serde_json::json;

use super::{Panel, W};
use crate::app::AppState;
use crate::render::{thumbnail, to_pixels};
use crate::scenes::Scene;
use crate::ui::icons;
use crate::ui::tokens::*;
use crate::ui::{Ui, measure};
use crate::widgets::adjust::{self, Model};

/// Which document and which looks the pictures show.
type Key = (usize, u64, usize);

#[derive(Default)]
pub struct State {
    pictures: RefCell<Option<(Key, Rc<Vec<Pixels>>)>>,
}

const GAP: f32 = 6.0;
/// Three tiles and two gaps use the content width of 263 px.
const TILE_W: f32 = 83.0;
const TILE_H: f32 = 52.0;
const PICTURE_H: f32 = 56.0;

/// Type, icon, and a name that fits into a tile. The complete name is in the tooltip.
const TILES: [(&str, &Icon, &str); 16] = [
    ("brightnessContrast", &icons::BRIGHTNESS, "Brightness"),
    ("levels", &icons::LEVELS, "Levels"),
    ("curves", &icons::CURVES, "Curves"),
    ("exposure", &icons::EXPOSURE, "Exposure"),
    ("vibrance", &icons::VIBRANCE, "Vibrance"),
    ("hueSaturation", &icons::HUE, "Hue"),
    ("colorBalance", &icons::BALANCE, "Balance"),
    ("blackAndWhite", &icons::BLACK_WHITE, "Black & white"),
    ("photoFilter", &icons::PHOTO_FILTER, "Photo filter"),
    ("channelMixer", &icons::MIXER, "Mixer"),
    ("colorLookup", &icons::LUT, "Lookup"),
    ("invert", &icons::INVERT, "Invert"),
    ("posterize", &icons::POSTERIZE, "Posterize"),
    ("threshold", &icons::THRESHOLD, "Threshold"),
    ("gradientMap", &icons::GRADIENT_MAP, "Gradient map"),
    ("selectiveColor", &icons::SELECTIVE_COLOR, "Selective"),
];

/// Where the values of a look come from.
enum Source {
    /// A preset of the engine.
    Preset(&'static str),
    /// Values that are different from the default values.
    Values(&'static [(&'static str, f64)]),
    /// A color filter with its density.
    Filter([u8; 3], u8),
}

const LOOKS: [(&str, &str, Source); 9] = [
    ("Warm", "photoFilter", Source::Filter([236, 138, 0], 30)),
    ("Cool", "photoFilter", Source::Filter([0, 109, 255], 26)),
    ("Vivid", "vibrance", Source::Values(&[("vibrance", 55.0), ("saturation", 12.0)])),
    ("Matte", "curves", Source::Preset("Matte")),
    ("High contrast", "curves", Source::Preset("Strong Contrast")),
    ("Faded", "hueSaturation", Source::Preset("Old Style")),
    ("Black & white", "blackAndWhite", Source::Preset("Red Filter")),
    ("Sepia", "hueSaturation", Source::Preset("Sepia")),
    ("Cyanotype", "hueSaturation", Source::Preset("Cyanotype")),
];

fn model(kind: &str, from: &Source) -> Option<Model> {
    match from {
        Source::Preset(name) => presets::builtin(kind, name),
        Source::Values(values) => {
            let mut m = adjust::new(kind)?;
            values.iter().all(|(key, v)| adjust::set_value(&mut m, key, json!(*v as i64))).then_some(m)
        }
        Source::Filter(color, density) => {
            let mut m = adjust::new(kind)?;
            (adjust::set_value(&mut m, "color", json!(color)) && adjust::set_value(&mut m, "density", json!(density))).then_some(m)
        }
    }
}

/// The looks of the program, then the presets that the person saved.
fn looks(st: &AppState) -> Vec<(String, Model)> {
    let own = st.session().v5.adjust.presets.iter().map(|p| (p.name.clone(), p.model.clone()));
    LOOKS.iter().filter_map(|(name, kind, from)| Some((name.to_string(), model(kind, from)?))).chain(own).collect()
}

/// Adds an adjustment layer and shows its settings. The look is part of the same undo step.
fn add(st: &mut AppState, name: Option<&str>, m: Model) {
    let mut p = json!({ "clip": false });
    if let Some(n) = name {
        p["name"] = json!(n);
    }
    if st.apply(&format!("layer.newAdjustmentLayer.{}", m.key()), &p).is_none() {
        return;
    }
    if name.is_some() {
        let s = st.session_mut();
        let i = s.active_layer_idx();
        if let Some(l) = s.doc.layers.get_mut(i) {
            s.v5.adjust.set_model(l, m, false);
        }
        st.touch();
    }
    st.show_panel(Panel::Properties);
}

/// A small copy of the middle of the document for each look. A drag on the canvas keeps the old pictures.
fn pictures(st: &AppState, looks: &[(String, Model)]) -> Rc<Vec<Pixels>> {
    let key = (st.active, st.revision, looks.len());
    let mut cache = st.panels.adjustments.pictures.borrow_mut();
    if let Some((k, p)) = cache.as_ref()
        && (*k == key || (st.gesture_active() && k.0 == key.0 && k.2 == key.2))
    {
        return p.clone();
    }
    let flat = st.flat();
    let (w, h) = (flat.w.max(1) as f32, flat.h.max(1) as f32);
    let ratio = TILE_W / PICTURE_H;
    let (cw, ch) = if w / h > ratio { (h * ratio, h) } else { (w, w / ratio) };
    let part = [cw.round().max(1.0), ch.round().max(1.0)];
    let offset = [-((w - part[0]) * 0.5).max(0.0) as i32, -((h - part[1]) * 0.5).max(0.0) as i32];
    let (size, rgba) = thumbnail(&flat, offset, part.map(|v| v as u32), [TILE_W as u32 * 2, PICTURE_H as u32 * 2]);
    drop(flat);
    let list: Vec<_> = looks
        .iter()
        .map(|(_, m)| {
            let mut px = rgba.clone();
            adjust::apply(m, &mut px, size[0] as usize);
            to_pixels((size, px))
        })
        .collect();
    let list = Rc::new(list);
    *cache = Some((key, list.clone()));
    list
}

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

fn grid(tiles: Vec<El>) -> El {
    let mut out = col().w(W).gap(GAP);
    let mut line = row().gap(GAP);
    let count = tiles.len();
    for (i, t) in tiles.into_iter().enumerate() {
        line = line.child(t);
        if i % 3 == 2 || i + 1 == count {
            out = out.child(std::mem::replace(&mut line, row().gap(GAP)));
        }
    }
    out
}

fn tile(ui: &Ui, kind: &'static str, icon: &'static Icon, name: &str) -> El {
    col()
        .key(format!("adjustment-{kind}"))
        .role("button")
        .help(format!("Add an adjustment layer: {}", adjust::label(kind)))
        .w(TILE_W)
        .h(TILE_H)
        .py(8.0)
        .gap(5.0)
        .items_center()
        .radius(size::R_BUTTON)
        .fill(ui.t.control)
        .hover(ui.t.control_hover)
        .hit()
        .on_press(move |st: &mut AppState| {
            if let Some(m) = adjust::new(kind) {
                add(st, None, m);
            }
        })
        .child(ui.icon(icon, 18.0, ui.t.text))
        .child(ui.text(measure::fit(name, TILE_W - 6.0, 11.0, 450.0), TY_SMALL, ui.t.text2))
}

fn look(ui: &Ui, i: usize, name: &str, m: &Model, px: &Pixels) -> El {
    let (title, m) = (name.to_string(), m.clone());
    col()
        .key(format!("look-{i}"))
        .role("button")
        .help(format!("Add the look {name} as an adjustment layer ({})", adjust::label(m.key())))
        .w(TILE_W)
        .gap(4.0)
        .items_center()
        .hit()
        .on_press(move |st: &mut AppState| add(st, Some(&title), m.clone()))
        .child(
            el().size(TILE_W, PICTURE_H)
                .radius(size::R_FIELD)
                .clip_rounded(size::R_FIELD)
                .border(1.0, ui.t.line)
                .child(el().size(TILE_W, PICTURE_H).pixels_fit(px, SurfaceFit::Fill)),
        )
        .child(ui.text(measure::fit(name, TILE_W - 4.0, 11.0, 450.0), TY_SMALL, ui.t.text2))
}

pub fn view(ui: &Ui) -> El {
    let looks = looks(ui.s);
    let px = pictures(ui.s, &looks);
    let tiles = TILES.iter().map(|(kind, icon, name)| tile(ui, *kind, *icon, name)).collect();
    let previews = looks.iter().zip(px.iter()).enumerate().map(|(i, ((name, m), p))| look(ui, i, name, m, p)).collect();
    col().w(W).child(grid(tiles)).child(ui.gap(8.0)).child(ui.section("Looks")).child(grid(previews))
}

pub fn scenes() -> Vec<Scene> {
    vec![("adjustments", |s| s.show_panel(Panel::Adjustments))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands;

    #[test]
    fn each_tile_adds_a_layer_in_one_step() {
        let mut st = AppState::new(true);
        for (kind, _, _) in TILES {
            assert!(commands::exists(&format!("layer.newAdjustmentLayer.{kind}")), "{kind}");
            let (layers, steps) = (st.session().doc.layers.len(), st.session().past.len());
            add(&mut st, None, adjust::new(kind).unwrap());
            assert_eq!(st.session().doc.layers.len(), layers + 1, "{kind}");
            assert_eq!(st.session().past.len(), steps + 1, "{kind}");
            let l = st.active_layer().unwrap();
            assert_eq!(adjust::of_layer(&st, l).key(), kind);
        }
    }

    #[test]
    fn each_look_has_its_own_values() {
        let st = AppState::new(true);
        let all = looks(&st);
        assert_eq!(all.len(), LOOKS.len());
        for (name, m) in &all {
            assert!(*m != adjust::new(m.key()).unwrap(), "{name}");
        }
    }

    #[test]
    fn a_look_is_one_step_and_undo_removes_it() {
        let mut st = AppState::new(true);
        let (layers, steps) = (st.session().doc.layers.len(), st.session().past.len());
        let (name, m) = looks(&st).swap_remove(3);
        add(&mut st, Some(&name), m.clone());
        assert_eq!(st.session().past.len(), steps + 1);
        let l = st.active_layer().unwrap();
        assert!(*adjust::of_layer(&st, l) == m);
        st.session_mut().undo();
        assert_eq!(st.session().doc.layers.len(), layers);
    }

    #[test]
    fn a_document_of_one_pixel_has_pictures() {
        let mut st = AppState::new(true);
        st.add_doc(rattlecraft_engine::session::StudioSession::new_blank("One", 1, 1, rattlecraft_engine::color::Rgba8::white()));
        let all = looks(&st);
        assert_eq!(pictures(&st, &all).len(), all.len());
    }
}
