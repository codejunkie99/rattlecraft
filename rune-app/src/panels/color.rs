//! The Color panel: a color picker that is always visible, matching colors, recent colors and the proof view.

use std::cell::Cell;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::studio_pro3::ColorProfile;
use rune::{El, col, el, row};

use super::W;
use crate::app::AppState;
use crate::dialogs::color_picker::{self, Mix, Model, Pictures, Press, Target};
use crate::tools::Tool;
use crate::ui::kit::Edit;
use crate::ui::tokens::size;
use crate::ui::{Look, Ui, icons};

/// Number of recent colors: two lines.
const RECENT: usize = 22;

#[derive(Default)]
pub struct State {
    /// The panel changes the background color.
    background: bool,
    model: Model,
    /// The numbers of the last color of the panel. A gray color keeps its hue here.
    mix: Cell<Mix>,
    /// What the press can print, and the color that this belongs to. A tool can change the color without this panel.
    press: Option<(Rgba8, Press)>,
    /// The last used colors, the newest first.
    pub recent: Vec<Rgba8>,
    /// The color at the start of the active drag, also for the color picker.
    pub(crate) before: Option<Mix>,
    /// Pictures of the color controls of this panel and of the color picker.
    pub(crate) pictures: Pictures,
}

/// The color that the panel shows. Tools, keys and commands change the engine directly, so the engine decides.
fn current(st: &AppState) -> Mix {
    let o = &st.panels.color;
    let s = st.session();
    let c = if o.background { s.background } else { s.foreground };
    let mut m = o.mix.get();
    if m.rgb() != c {
        m.set_rgb(c);
        o.mix.set(m);
    }
    m
}

/// The receiver of all color controls of the panel.
fn change(st: &mut AppState, mut mix: Mix, phase: Edit) {
    if phase == Edit::Begin {
        return;
    }
    let press = color_picker::manage(st, &mut mix);
    let c = mix.rgb();
    let o = &mut st.panels.color;
    o.press = press.map(|p| (c, p));
    o.mix.set(mix);
    let background = o.background;
    let s = st.session_mut();
    *(if background { &mut s.background } else { &mut s.foreground }) = c;
    if phase == Edit::End {
        remember(st, c);
    }
}

/// Uses a color from a swatch for the active color of the panel.
pub fn use_color(st: &mut AppState, c: Rgba8) {
    let mix = current(st);
    color_picker::set_once(st, mix, [c.r, c.g, c.b], change);
}

/// Puts a color at the start of the recent colors.
pub fn remember(st: &mut AppState, c: Rgba8) {
    let list = &mut st.panels.color.recent;
    list.retain(|o| *o != c);
    list.insert(0, c);
    list.truncate(RECENT);
}

/// Colors that match, by the difference of their hues in degrees.
const HARMONIES: [(&str, &[f32]); 5] = [
    ("Complement", &[0.0, 180.0]),
    ("Split", &[0.0, 150.0, 210.0]),
    ("Analog", &[-30.0, 0.0, 30.0]),
    ("Triad", &[0.0, 120.0, 240.0]),
    ("Square", &[0.0, 90.0, 180.0, 270.0]),
];

fn harmony(mix: Mix, turn: f32) -> Rgba8 {
    if turn == 0.0 {
        return mix.rgb();
    }
    let [h, s, b] = mix.hsb();
    let mut m = mix;
    m.set_hsb([(h + turn).rem_euclid(360.0), s, b]);
    m.rgb()
}

pub fn header(ui: &Ui) -> Option<El> {
    let names: Vec<&str> = Model::ALL.iter().map(|m| m.name()).collect();
    let at = ui.s.panels.color.model as usize;
    Some(ui.segmented("color-model", &names, at, 184.0, |st, i| st.panels.color.model = Model::ALL[i.min(3)]))
}

/// The foreground and the background color. A press selects the color that the panel changes, the next press opens the picker.
fn pair(ui: &Ui) -> El {
    let s = ui.s.session();
    let back = ui.s.panels.color.background;
    let one = |key: &str, name: &str, c: Rgba8, x: f32, background: bool| {
        let on = back == background;
        let frame = el().absolute(x, 0.0).size(30.0, 28.0).radius(size::R_BUTTON);
        let frame = if on { frame.border(2.0, ui.t.accent) } else { frame };
        let help = if on { format!("{name} color. Press to open the color picker") } else { format!("{name} color. Press to change it here") };
        frame
            .key(key.to_string())
            .role("button")
            .help(help)
            .hit()
            .on_press(move |st: &mut AppState| {
                if st.panels.color.background == background {
                    color_picker::open(st, if background { Target::Background } else { Target::Foreground });
                } else {
                    st.commit_typing();
                    st.panels.color.background = background;
                    refresh(st);
                }
            })
            .child(el().absolute(4.0, 4.0).size(22.0, 20.0).radius(3.0).fill(color_picker::fill(c)).border(1.0, ui.t.line_strong))
    };
    el().size(62.0, 28.0).child(one("color-fg", "Foreground", s.foreground, 0.0, false)).child(one("color-bg", "Background", s.background, 32.0, true))
}

/// Calculates the ink warning again after a change that did not come from the controls.
fn refresh(st: &mut AppState) {
    let mut m = current(st);
    let press = color_picker::manage(st, &mut m);
    st.panels.color.press = press.map(|p| (m.rgb(), p));
}

fn swap(st: &mut AppState) {
    let s = st.session_mut();
    std::mem::swap(&mut s.foreground, &mut s.background);
    refresh(st);
}

fn reset(st: &mut AppState) {
    let s = st.session_mut();
    (s.foreground, s.background) = (Rgba8::black(), Rgba8::white());
    refresh(st);
}

const PROFILES: [ColorProfile; 4] = [ColorProfile::Srgb, ColorProfile::DisplayP3, ColorProfile::AdobeRgb, ColorProfile::ProPhotoRgb];

pub fn view(ui: &Ui) -> El {
    let st = ui.s;
    let o = &st.panels.color;
    let m = current(st);
    let press = o.press.filter(|(c, p)| p.out && *c == m.rgb()).map(|p| p.1);

    let top = row()
        .w(W)
        .h(28.0)
        .gap(4.0)
        .items_center()
        .child(pair(ui))
        .child(ui.icon_btn_sm("color-swap", &icons::SWAP, "Exchange the colors (X)", Look::Idle).on_press(swap))
        .child(ui.icon_btn_sm("color-reset", &icons::RESET, "Black and white (D)", Look::Idle).on_press(reset))
        .child(ui.icon_btn_sm("color-pick", &icons::EYEDROPPER, "Take a color from the picture", Look::on(st.tools.tool == Tool::Eyedropper)).on_press(|st: &mut AppState| {
            st.tools.sample.to_background = st.panels.color.background;
            st.set_tool(Tool::Eyedropper);
        }))
        .child(ui.spacer())
        .child(color_picker::hex_field(ui, "color-hex", m, 100.0, change));

    let mut sliders = col().w(W);
    for i in 0..o.model.channels().len() {
        sliders = sliders.child(color_picker::slider(ui, &format!("color-{}-{i}", o.model.name().to_lowercase()), m, o.model, i, W, change));
    }

    let mut out = col()
        .w(W)
        .gap(8.0)
        .child(top)
        .child(color_picker::square(ui, "color-square", m, [W, 124.0], change))
        .child(el().w(W).h(16.0).child(el().absolute(0.0, 1.0).child(color_picker::hue_strip(ui, "color-hue", m, [W, 14.0], change))))
        .child(sliders);
    if let Some(p) = press {
        out = out.child(color_picker::gamut_button(ui, "color-gamut", m, p, change));
    }

    let mut match_list = col().w(W).child(ui.section("Matching colors"));
    for (n, (name, turns)) in HARMONIES.iter().enumerate() {
        let mut line = row().gap(4.0);
        for (i, turn) in turns.iter().enumerate() {
            let c = harmony(m, *turn);
            let e = ui.swatch(format!("color-match-{n}-{i}"), color_picker::fill(c), 20.0).role("button").help(format!("#{}", color_picker::hex(c)));
            line = line.child(e.hit().on_press(move |st: &mut AppState| use_color(st, c)));
        }
        match_list = match_list.child(row().w(W).h(28.0).items_center().justify_between().child(ui.label2(*name)).child(line));
    }

    let mut recent = col().w(W).child(ui.section("Recent colors"));
    if o.recent.is_empty() {
        recent = recent.child(ui.paragraph("The colors that you use appear here.", W));
    } else {
        let names: Vec<String> = o.recent.iter().map(|c| format!("#{}", color_picker::hex(*c))).collect();
        recent = recent.child(color_picker::swatches(ui, "color-recent", names.iter().map(String::as_str).zip(o.recent.iter().copied()), W, 20.0, |st, i| {
            if let Some(c) = st.panels.color.recent.get(i).copied() {
                use_color(st, c);
            }
        }));
    }

    let session = st.session();
    let profiles: Vec<String> = PROFILES.iter().map(|p| if *p == ColorProfile::Srgb { "Off".to_string() } else { p.label().to_string() }).collect();
    let at = PROFILES.iter().position(|p| *p == session.proof_profile);
    let proof = col()
        .w(W)
        .child(ui.section("View"))
        .child(
            row().w(W).py(4.0).justify_between().child(row().h(size::FIELD_H).items_center().child(ui.label2("Soft proof"))).child(ui.select_inline("color-proof", &profiles, at, 140.0, |st, i| {
                st.session_mut().proof_profile = PROFILES[i.min(3)];
                st.touch();
            })),
        )
        .child(ui.switch_row("color-warning", "Gamut warning", session.gamut_warning, |st, on| {
            st.session_mut().gamut_warning = on;
            st.touch();
        }));

    out.child(match_list).child(recent).child(proof).child(ui.gap(4.0))
}

/// States for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn panel(st: &mut AppState) {
        st.panel = Some(super::Panel::Color);
        for c in [[34, 87, 122], [56, 163, 165], [87, 204, 153], [128, 237, 153], [214, 92, 48]] {
            use_color(st, Rgba8::new(c[0], c[1], c[2], 255));
        }
    }
    vec![
        ("color_panel", panel),
        ("color_panel_cmyk", |st| {
            panel(st);
            st.panels.color.model = Model::Cmyk;
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba8 = Rgba8 { r: 255, g: 0, b: 0, a: 255 };

    #[test]
    fn the_panel_changes_the_selected_color_without_an_undo_step() {
        let mut st = AppState::new(true);
        let (fg, steps) = (st.session().foreground, st.session().past.len());
        use_color(&mut st, RED);
        assert_eq!(st.session().foreground, RED);
        st.panels.color.background = true;
        use_color(&mut st, fg);
        assert_eq!((st.session().foreground, st.session().background), (RED, fg));
        assert_eq!(st.panels.color.recent, [fg, RED]);
        assert_eq!(st.session().past.len(), steps);
        swap(&mut st);
        assert_eq!((st.session().foreground, st.session().background), (fg, RED));
        reset(&mut st);
        assert_eq!((st.session().foreground, st.session().background), (Rgba8::black(), Rgba8::white()));
    }

    #[test]
    fn a_color_from_a_tool_reaches_the_panel_and_gray_keeps_the_hue() {
        let mut st = AppState::new(true);
        st.session_mut().foreground = Rgba8::new(0, 0, 255, 255);
        assert_eq!(current(&st).hsb(), [240.0, 100.0, 100.0]);
        st.session_mut().foreground = Rgba8::new(90, 90, 90, 255);
        assert_eq!(current(&st).hsb()[0], 240.0);
        assert_eq!(current(&st).rgb(), Rgba8::new(90, 90, 90, 255));
    }

    #[test]
    fn recent_colors_are_unique_and_limited() {
        let mut st = AppState::new(true);
        for i in 0..60 {
            remember(&mut st, Rgba8::new(i % 30, 0, 0, 255));
        }
        assert_eq!(st.panels.color.recent.len(), RECENT);
        assert_eq!(st.panels.color.recent[0].r, 29);
    }

    #[test]
    fn matching_colors_have_the_same_saturation_and_brightness() {
        let m = Mix::new(RED);
        assert_eq!(harmony(m, 180.0), Rgba8::new(0, 255, 255, 255));
        assert_eq!(harmony(m, 120.0), Rgba8::new(0, 255, 0, 255));
        assert_eq!(harmony(m, 270.0), Rgba8::new(128, 0, 255, 255));
        assert_eq!(harmony(m, 0.0), RED);
        assert_eq!(harmony(Mix::new(Rgba8::new(80, 80, 80, 255)), 90.0), Rgba8::new(80, 80, 80, 255));
    }
}
