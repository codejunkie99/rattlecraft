//! The Channels panel: the color channels of the document and the saved selections (alpha channels).

use std::cell::RefCell;

use rattlecraft_engine::color::ColorMode;
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::session::StudioSession;
use rune::{Color, El, Icon, Mods, Pixels, Tx, col, el, row, text};
use serde_json::json;

use super::W;
use super::layers::{command, way};
use crate::app::AppState;
use crate::commands;
use crate::render;
use crate::scenes::Scene;
use crate::ui::tokens::*;
use crate::ui::{Look, Ui, icons, measure};

const ROW: f32 = 36.0;
const THUMB: [u32; 2] = [34, 24];

#[derive(Default)]
pub struct State {
    /// The alpha channel that the buttons of the footer use. None means the composite or the solo channel.
    alpha: Option<usize>,
    /// Small gray pictures of the color channels, with the revision that they show.
    /// The tab, the revision, the color mode and the pictures.
    thumbs: RefCell<Option<(u64, u64, ColorMode, Vec<Pixels>)>>,
}

/// The channels of a color mode.
fn names(mode: ColorMode) -> &'static [&'static str] {
    match mode {
        ColorMode::Rgb | ColorMode::Indexed => &["Red", "Green", "Blue"],
        ColorMode::Gray => &["Gray"],
        ColorMode::Cmyk => &["Cyan", "Magenta", "Yellow", "Black"],
        ColorMode::Lab => &["Lightness", "a", "b"],
        ColorMode::Bitmap => &["Bitmap"],
    }
}

fn mode_name(mode: ColorMode) -> &'static str {
    match mode {
        ColorMode::Rgb => "RGB",
        ColorMode::Indexed => "Indexed color",
        ColorMode::Gray => "Grayscale",
        ColorMode::Cmyk => "CMYK",
        ColorMode::Lab => "Lab",
        ColorMode::Bitmap => "Bitmap",
    }
}

/// The value of one channel of a pixel, for pictures and selections. None is the brightness.
fn value(mode: ColorMode, channel: Option<usize>, [r, g, b]: [u8; 3]) -> u8 {
    let (rf, gf, bf) = (r as f32, g as f32, b as f32);
    let luma = 0.299 * rf + 0.587 * gf + 0.114 * bf;
    let v = match (mode, channel) {
        (ColorMode::Rgb | ColorMode::Indexed, Some(c)) => [rf, gf, bf][c.min(2)],
        (ColorMode::Cmyk, Some(c)) => {
            let k = 255.0 - rf.max(gf).max(bf);
            // A dark place has much ink, so it is dark in the picture of the channel.
            match c {
                0 => rf + k,
                1 => gf + k,
                2 => bf + k,
                _ => 255.0 - k,
            }
        }
        (ColorMode::Lab, Some(1)) => 128.0 + (rf - gf) * 0.5,
        (ColorMode::Lab, Some(2)) => 128.0 + (gf - bf) * 0.5,
        _ => luma,
    };
    v.round().clamp(0.0, 255.0) as u8
}

/// The pictures of the composite and of each color channel. A view of one channel does not change them.
fn thumbs(st: &AppState) -> Vec<Pixels> {
    let s = st.session();
    let (tab, mode) = (st.tab().id, s.color_mode);
    let mut cache = st.panels.channels.thumbs.borrow_mut();
    let complete = s.solo_channel.is_none() && s.channel_vis == [true; 4];
    if let Some((t, revision, m, list)) = &*cache
        && (*t, *m) == (tab, mode)
        && (*revision == st.revision || !complete)
    {
        return list.clone();
    }
    let picture = |p: &Surface| render::thumbnail(p, [0, 0], st.doc_size(), THUMB);
    // The picture of the stage shows only the visible channels.
    let (size, rgba) = if complete { picture(&st.flat()) } else { picture(&s.composite_output()) };
    let mut list = vec![Pixels::from_rgba(size[0], size[1], rgba.clone())];
    for c in 0..names(mode).len() {
        let mut data = rgba.clone();
        for p in data.chunks_exact_mut(4) {
            let v = value(mode, Some(c), [p[0], p[1], p[2]]);
            p[..3].fill(v);
        }
        list.push(Pixels::from_rgba(size[0], size[1], data));
    }
    *cache = Some((tab, st.revision, mode, list.clone()));
    list
}

/// A small gray picture of a mask.
fn mask_thumb(m: &Mask8) -> Pixels {
    let [w, h] = THUMB;
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = ((x * 2 + 1) * m.w / (w * 2), (y * 2 + 1) * m.h / (h * 2));
            let v = m.data.get((sy * m.w + sx) as usize).copied().unwrap_or(0);
            data.extend([v, v, v, 255]);
        }
    }
    Pixels::from_rgba(w, h, data)
}

// ---- Actions ----

fn show_all(st: &mut AppState) {
    st.panels.channels.alpha = None;
    let s = st.session_mut();
    s.solo_channel = None;
    s.channel_vis = [true; 4];
    st.touch();
}

fn toggle_visible(st: &mut AppState, i: usize) {
    let s = st.session_mut();
    s.solo_channel = None;
    if let Some(v) = s.channel_vis.get_mut(i) {
        *v ^= true;
    }
    st.touch();
}

/// Shows a channel together with the others that are shown, or hides it again. One channel always stays.
fn toggle_shown(st: &mut AppState, i: usize) {
    st.panels.channels.alpha = None;
    let s = st.session_mut();
    let count = names(s.color_mode).len().min(4);
    if let Some(c) = s.solo_channel.take() {
        s.channel_vis = std::array::from_fn(|k| k == c);
    }
    if i < count {
        s.channel_vis[i] ^= true;
        if !s.channel_vis[..count].contains(&true) {
            s.channel_vis[i] = true;
        }
    }
    if !s.channel_vis[..count].contains(&false) {
        s.channel_vis = [true; 4];
    }
    st.touch();
}

/// A press on the row of a color channel. The command key loads the channel as a selection, and Shift shows several channels.
fn press_channel(st: &mut AppState, i: usize, mods: Mods) {
    if command(mods) {
        load_channel(st, Some(i), way(mods));
    } else if mods.shift {
        toggle_shown(st, i);
    } else {
        solo(st, i);
    }
}

/// Shows one channel alone. A second press shows all channels again.
fn solo(st: &mut AppState, i: usize) {
    st.panels.channels.alpha = None;
    let s = st.session_mut();
    s.solo_channel = if s.solo_channel == Some(i) { None } else { Some(i) };
    st.touch();
}

fn save_selection(st: &mut AppState) {
    if st.run("select.saveToAlpha", json!({})) {
        st.panels.channels.alpha = st.session().alpha_channels.len().checked_sub(1);
    }
}

/// Makes a selection from the chosen alpha channel, from the solo channel, or from the brightness of the picture.
fn load_selection(st: &mut AppState) {
    if let Some(i) = chosen(st) {
        st.run("select.loadFromAlpha", json!({"index": i}));
        return;
    }
    let solo = st.session().solo_channel;
    load_channel(st, solo, "new");
}

/// Makes a selection from a color channel, or from the brightness for None. `way` tells how it changes the old selection.
fn load_channel(st: &mut AppState, channel: Option<usize>, way: &'static str) {
    let mode = st.session().color_mode;
    let solo = st.session().solo_channel;
    // The view shows a solo channel as gray, so the selection needs the picture with all channels.
    let vis = std::mem::replace(&mut st.session_mut().channel_vis, [true; 4]);
    st.session_mut().solo_channel = None;
    st.touch();
    let mut mask = channel_mask(&st.flat(), mode, channel);
    let s = st.session_mut();
    (s.solo_channel, s.channel_vis) = (solo, vis);
    st.edit_once("Load Channel", |s| {
        if (mask.w, mask.h) == (s.doc.w, s.doc.h) {
            // Without a selection, all of the picture is the old value.
            let old = |i: usize| if s.doc.has_selection { s.doc.selection.data.get(i).copied().unwrap_or(0) } else { 255 };
            for (i, n) in mask.data.iter_mut().enumerate() {
                *n = match way {
                    "add" if s.doc.has_selection => old(i).max(*n),
                    "subtract" => old(i).min(255 - *n),
                    "intersect" => old(i).min(*n),
                    _ => *n,
                };
            }
            s.doc.selection = mask;
            s.doc.has_selection = true;
        }
    });
}

fn channel_mask(flat: &Surface, mode: ColorMode, channel: Option<usize>) -> Mask8 {
    let mut mask = Mask8::new(flat.w, flat.h, 0);
    for (m, p) in mask.data.iter_mut().zip(flat.data.chunks_exact(4)) {
        *m = (value(mode, channel, [p[0], p[1], p[2]]) as u16 * p[3] as u16 / 255) as u8;
    }
    mask
}

fn delete_channel(st: &mut AppState) {
    let Some(i) = chosen(st) else { return };
    if commands::exists("channels.delete") {
        let name = st.session().alpha_channels[i].name.clone();
        st.run("channels.delete", json!({"channel": name}));
    } else {
        st.edit_once("Delete Channel", |s| {
            s.alpha_channels.remove(i);
        });
    }
    st.panels.channels.alpha = None;
}

/// The chosen alpha channel, if it still exists.
fn chosen(st: &AppState) -> Option<usize> {
    st.panels.channels.alpha.filter(|i| *i < st.session().alpha_channels.len())
}

// ---- View ----

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    let s = ui.s.session();
    let list = names(s.color_mode);
    let pictures = thumbs(ui.s);
    let alpha = chosen(ui.s);
    let mut rows = col().w_full().px(size::PAD).pt(4.0);

    let all = s.solo_channel.is_none() && s.channel_vis == [true; 4];
    let eye = eye(ui, "ch-eye-all".into(), all, "all channels").on_press(show_all);
    rows = rows.child(channel_row(ui, "ch-composite", eye, pictures.first(), mode_name(s.color_mode), all && alpha.is_none()).on_press(|st: &mut AppState, tx: &mut Tx| {
        if command(tx.mods()) {
            return load_channel(st, None, way(tx.mods()));
        }
        show_all(st);
    }));
    if list.len() > 1 {
        for (i, name) in list.iter().enumerate() {
            let shown = s.solo_channel.map_or(s.channel_vis.get(i).copied().unwrap_or(true), |c| c == i);
            let eye = self::eye(ui, format!("ch-eye-{i}"), shown, "channel").on_press(move |st: &mut AppState| toggle_visible(st, i));
            // Some channels, but not all of them, are a choice too.
            let on = s.solo_channel == Some(i) || (s.solo_channel.is_none() && !all && s.channel_vis.get(i) == Some(&true));
            let r = channel_row(ui, &format!("ch-solo-{i}"), eye, pictures.get(i + 1), name, on && alpha.is_none());
            rows = rows.child(r.help("Show only this channel. Press again to show all.").on_press(move |st: &mut AppState, tx: &mut Tx| press_channel(st, i, tx.mods())));
        }
    }
    rows = rows.child(el().w(W).h(9.0).child(el().absolute(0.0, 4.0).size(W, 1.0).fill(ui.t.line)));
    if s.alpha_channels.is_empty() {
        let help = "A saved selection becomes a channel here. Make a selection and save it to use it again.";
        rows = rows.child(col().w(W).py(8.0).gap(4.0).child(ui.label2("No saved selections")).child(ui.paragraph(help, W)));
    }
    for (i, a) in s.alpha_channels.iter().enumerate() {
        let sign = row().size(24.0, 24.0).center().child(ui.icon(&icons::MASK, 14.0, ui.t.text3));
        let r = channel_row(ui, &format!("ch-alpha-{i}"), sign, Some(&mask_thumb(&a.mask)), &a.name, alpha == Some(i));
        rows = rows.child(r.on_press(move |st: &mut AppState, tx: &mut Tx| {
            if command(tx.mods()) {
                st.run("select.loadFromAlpha", json!({"index": i, "mode": way(tx.mods())}));
                return;
            }
            let c = &mut st.panels.channels.alpha;
            *c = if *c == Some(i) { None } else { Some(i) };
        }));
    }
    let body = ui.panel_body("ch-list", rows);
    col().w_full().h_full().child(body).child(ui.hr()).child(footer(ui, s, alpha))
}

fn eye(ui: &Ui, key: String, on: bool, what: &str) -> El {
    let help = format!("{} {what}", if on { "Hide" } else { "Show" });
    ui.icon_btn_sm(key, if on { &icons::EYE } else { &icons::EYE_OFF }, &help, Look::Idle)
}

fn channel_row(ui: &Ui, key: &str, left: El, picture: Option<&Pixels>, name: &str, on: bool) -> El {
    let t = ui.t;
    let picture = match picture {
        Some(px) => ui.thumb(px, THUMB[0] as f32, THUMB[1] as f32),
        None => el().size(THUMB[0] as f32, THUMB[1] as f32),
    };
    row()
        .key(key.to_string())
        .role("option")
        .w(W)
        .h(ROW)
        .px(3.0)
        .gap(6.0)
        .items_center()
        .radius(size::R_FIELD)
        .fill(if on { t.selection } else { Color::TRANSPARENT })
        .hover(if on { t.selection } else { t.hover })
        .hit()
        .child(left)
        .child(picture)
        .child(text(measure::fit(name, W - 84.0, 12.0, 450.0)).font(TY).color(t.text))
}

fn footer(ui: &Ui, s: &StudioSession, alpha: Option<usize>) -> El {
    let button = |key: &str, ic: &'static Icon, help: &str, on: bool, act: fn(&mut AppState)| {
        let b = ui.icon_btn(key, ic, help, Look::enabled(on));
        if on { b.on_press(act) } else { b }
    };
    let load = match (alpha, s.solo_channel) {
        (Some(_), _) => "Load the saved selection",
        (_, Some(_)) => "Load this channel as a selection",
        _ => "Load the brightness as a selection",
    };
    row()
        .w_full()
        .h(ROW)
        .px(size::PAD)
        .gap(4.0)
        .items_center()
        .child(button("ch-load", &icons::MARQUEE, load, !s.doc.layers.is_empty(), load_selection))
        .child(button("ch-save", &icons::MASK, "Save the selection as a channel", s.doc.has_selection, save_selection))
        .child(ui.spacer())
        .child(button("ch-delete", &icons::TRASH, "Delete the saved selection", alpha.is_some(), delete_channel))
}

const SCENES: &[Scene] = &[("channels_saved", |s| {
    s.show_lower(super::Lower::Channels);
    s.cmd("select.all");
    s.apply("select.modify.contract", &json!({"radius": 90, "applyAtCanvasBounds": true}));
    s.apply("select.saveToAlpha", &json!({"name": "Frame"}));
    s.apply("select.modify.contract", &json!({"radius": 60, "applyAtCanvasBounds": true}));
    s.apply("select.saveToAlpha", &json!({"name": "Center"}));
    s.panels.channels.alpha = Some(1);
})];

pub fn scenes() -> Vec<Scene> {
    SCENES.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_key_loads_a_channel_and_shift_shows_several() {
        let mut st = AppState::new(true);
        st.show_lower(crate::panels::Lower::Channels);
        let mut rt = rune::Runtime::new(st, crate::shell::view, (1440.0, 900.0), rune::Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let mut press = |key: &str, mods: Mods| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("the window has no element {key}"));
            rt.physical_input(rune::PhysicalInput::Modifiers(mods));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            // After one second the next press at this place is not a double press.
            rt.frame(1.0);
            let s = rt.state.session();
            let sum: u64 = if s.doc.has_selection { s.doc.selection.data.iter().map(|v| *v as u64).sum() } else { 0 };
            (sum, s.solo_channel, s.channel_vis)
        };
        let none = Mods::default();
        let (red, solo, _) = press("ch-solo-0", Mods { ctrl: true, ..none });
        assert!(red > 0 && solo.is_none(), "the channel becomes a selection, and the view does not change");
        let (more, ..) = press("ch-solo-2", Mods { ctrl: true, shift: true, ..none });
        assert!(more > red, "Shift adds the second channel");
        let (less, ..) = press("ch-solo-2", Mods { ctrl: true, alt: true, ..none });
        assert!(less < more, "Alt takes a channel away");
        assert_eq!(press("ch-solo-0", none).1, Some(0));
        let (_, solo, shown) = press("ch-solo-2", Mods { shift: true, ..none });
        assert_eq!((solo, &shown[..3]), (None, &[true, false, true][..]));
        assert_eq!(press("ch-solo-1", Mods { shift: true, ..none }).2, [true; 4]);
    }

    #[test]
    fn a_solo_channel_and_the_composite() {
        let mut st = AppState::new(true);
        solo(&mut st, 1);
        assert_eq!(st.session().solo_channel, Some(1));
        solo(&mut st, 1);
        assert_eq!(st.session().solo_channel, None);
        toggle_visible(&mut st, 0);
        assert!(!st.session().channel_vis[0]);
        show_all(&mut st);
        assert_eq!(st.session().channel_vis, [true; 4]);
    }

    #[test]
    fn a_selection_can_be_saved_loaded_and_deleted() {
        let mut st = AppState::new(true);
        st.cmd("select.all");
        st.apply("select.modify.contract", &json!({"radius": 40, "applyAtCanvasBounds": true}));
        let saved = st.session().doc.selection.data.clone();
        save_selection(&mut st);
        assert_eq!(chosen(&st), Some(0));
        st.cmd("select.deselect");
        load_selection(&mut st);
        assert!(st.session().doc.has_selection);
        assert_eq!(st.session().doc.selection.data, saved);
        delete_channel(&mut st);
        assert!(st.session().alpha_channels.is_empty());
        assert_eq!(chosen(&st), None);
    }

    #[test]
    fn a_color_channel_becomes_a_selection_and_the_view_stays() {
        let mut st = AppState::new(true);
        solo(&mut st, 2);
        load_selection(&mut st);
        let s = st.session();
        assert!(s.doc.has_selection);
        assert_eq!(s.solo_channel, Some(2));
        assert!(s.doc.selection.data.iter().any(|v| *v > 0));
    }

    #[test]
    fn each_mode_has_values_for_its_channels() {
        for mode in [ColorMode::Rgb, ColorMode::Gray, ColorMode::Cmyk, ColorMode::Lab, ColorMode::Indexed, ColorMode::Bitmap] {
            for c in 0..names(mode).len() {
                value(mode, Some(c), [255, 0, 128]);
            }
        }
        assert_eq!(value(ColorMode::Rgb, Some(0), [200, 10, 20]), 200);
        assert_eq!(value(ColorMode::Cmyk, Some(3), [0, 0, 0]), 0);
        assert_eq!(value(ColorMode::Rgb, None, [255, 255, 255]), 255);
    }
}
