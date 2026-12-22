//! The Character panel: font, size, spacing, alignment, color and letter case of the active type layer. Without a type
//! layer, the panel sets the style of the next text.

use std::cell::RefCell;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::text_engine::{TypeLayerSpec, rasterize_type_layer};
use rune::{Color, El, Pixels, SurfaceFit, col, el, row, text};

use super::W;
use crate::app::AppState;
use crate::dialogs::color_picker::{self, Target};
use crate::tools::Tool;
use crate::tools::type_::{ALIGN, FONTS, set_once};
use crate::ui::kit::TextEditBox;
use crate::ui::tokens::{TY, rgb, size};
use crate::ui::{Button, Look, Num, Ui, icons};

/// The size of a font sample in pixels. The panel shows it at half of this size.
const SAMPLE: [u32; 2] = [232, 48];

#[derive(Default)]
pub struct State {
    pub search: TextEditBox,
    /// One picture for each font, and if they belong to a dark palette.
    samples: RefCell<Option<(bool, Vec<Pixels>)>>,
}

/// The fonts whose names contain the search text.
fn matches(search: &str) -> Vec<usize> {
    let search = search.trim().to_lowercase();
    (0..FONTS.len()).filter(|i| FONTS[*i].label().to_lowercase().contains(&search)).collect()
}

fn samples(ui: &Ui) -> Vec<Pixels> {
    let cache = &ui.s.panels.character.samples;
    if let Some((dark, list)) = &*cache.borrow()
        && *dark == ui.t.dark
    {
        return list.clone();
    }
    let v = if ui.t.dark { 230 } else { 30 };
    let list: Vec<Pixels> = FONTS
        .iter()
        .map(|font| {
            let mut s = Surface::blank(SAMPLE[0], SAMPLE[1]);
            let spec = TypeLayerSpec { text: "Handgloves".into(), font: *font, size_px: 32.0, color: Rgba8::new(v, v, v, 255), x: 2, y: 4, ..Default::default() };
            rasterize_type_layer(&mut s, &spec);
            Pixels::from_rgba(s.w, s.h, s.data)
        })
        .collect();
    *cache.borrow_mut() = Some((ui.t.dark, list.clone()));
    list
}

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

fn font_row(ui: &Ui, i: usize, sample: &Pixels, on: bool) -> El {
    let t = ui.t;
    row()
        .key(format!("ch-font-{i}"))
        .role("option")
        .w_full()
        .h(32.0)
        .px(8.0)
        .radius(size::R_BUTTON)
        .items_center()
        .justify_between()
        .fill(if on { t.press } else { Color::TRANSPARENT })
        .hover(if on { t.press } else { t.hover })
        .hit()
        .on_press(move |st: &mut AppState| set_once(st, "Font", move |s| s.font = FONTS[i]))
        .child(text(FONTS[i].label().to_string()).font(TY).color(t.text))
        .child(el().size(SAMPLE[0] as f32 * 0.5, SAMPLE[1] as f32 * 0.5).pixels_fit(sample, SurfaceFit::Fill))
}

pub fn view(ui: &Ui) -> El {
    let o = &ui.s.tools.type_;
    let spec = ui.s.active_type().map(|(_, s)| s.clone());
    let active = spec.is_some();
    let new = || TypeLayerSpec { font: o.font, size_px: o.size, align: o.align, color: ui.s.session().foreground, ..Default::default() };
    let spec = spec.unwrap_or_else(new);
    let half = (W - 8.0) * 0.5;

    let mut body = col().w_full().gap(8.0);
    if !active {
        body = body.child(ui.paragraph("No type layer is active. These values are for the next text.", W));
    }
    let state = &ui.s.panels.character;
    body = body.child(ui.input("ch-search", &state.search.0, "Search fonts", W, |st| &mut st.panels.character.search.0));
    let found = matches(&state.search.0.text);
    let pictures = samples(ui);
    let mut list = col().w_full().gap(2.0);
    for i in &found {
        list = list.child(font_row(ui, *i, &pictures[*i], FONTS[*i] == spec.font));
    }
    if found.is_empty() {
        list = list.child(ui.paragraph("No font has this name.", W)).child(ui.gap(4.0)).child(
            ui.btn("ch-search-clear", "Show all fonts", Button::Secondary).on_press(|st: &mut AppState| st.panels.character.search = TextEditBox::default()),
        );
    }
    body = body.child(list).child(ui.hr());

    let size_num = Num::new(spec.size_px, 6.0, 1296.0, "px").step(1.0, 1).curve(2.0);
    let lines = Num::new(spec.line_height * 100.0, 80.0, 300.0, "%");
    let mut numbers = row().w_full().gap(8.0).child(ui.num_field("ch-size", "Size", size_num, half, |st, v, phase| st.edit_type("Font Size", phase, move |s| s.size_px = v)));
    if active {
        numbers = numbers.child(ui.num_field("ch-lines", "Lines", lines, half, |st, v, phase| st.edit_type("Line Height", phase, move |s| s.line_height = v / 100.0)));
    }
    body = body.child(numbers);
    if active {
        let tracking = Num::new(spec.tracking, -50.0, 200.0, "px").step(0.5, 1);
        body = body.child(ui.slider("ch-tracking", "Letter spacing", tracking, 0.0, W, |st, v, phase| st.edit_type("Letter Spacing", phase, move |s| s.tracking = v)));
    }
    let align = ui.segmented_icons(
        "ch-align",
        &[(&icons::TEXT_LEFT, "Align left"), (&icons::TEXT_CENTER, "Center"), (&icons::TEXT_RIGHT, "Align right")],
        ALIGN.iter().position(|a| *a == spec.align).unwrap_or(0),
        |st, i| set_once(st, "Align Type", move |s| s.align = ALIGN[i]),
    );
    body = body.child(ui.prop_row("Alignment", align));
    let c = spec.color;
    let color = ui.swatch("ch-color", rgb(c.r, c.g, c.b), 24.0).role("button").help("Text color").hit().on_press(|st: &mut AppState| color_picker::open(st, Target::Type));
    body = body.child(ui.prop_row("Color", color));

    if active {
        let mut case = row().gap(4.0);
        for (i, (key, name)) in [("ch-upper", "AB"), ("ch-lower", "ab"), ("ch-title", "Ab")].into_iter().enumerate() {
            let help = ["Change to upper case", "Change to lower case", "Start each word with a capital letter"][i];
            case = case.child(ui.btn_look(key, name, Button::Secondary, Look::Idle).help(help).on_press(move |st: &mut AppState| set_once(st, "Letter Case", move |s| s.text = with_case(&s.text, i))));
        }
        body = body.child(ui.prop_row("Letter case", case));
    } else {
        body = body.child(ui.btn("ch-tool", "Select the Type tool", Button::Secondary).on_press(|st: &mut AppState| st.set_tool(Tool::Type)));
    }
    // The dock scrolls the panel.
    body
}

/// The text in upper case (0), in lower case (1), or with a capital letter at the start of each word (2).
fn with_case(text: &str, case: usize) -> String {
    match case {
        0 => text.to_uppercase(),
        1 => text.to_lowercase(),
        _ => {
            let mut out = String::with_capacity(text.len());
            let mut start = true;
            for c in text.chars() {
                if start { out.extend(c.to_uppercase()) } else { out.extend(c.to_lowercase()) }
                start = !(c.is_alphanumeric() || c == '\'' || c == '’');
            }
            out
        }
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("character", |s| {
            let id = s.session_mut().add_type_layer("Open light".into(), 120, 160, 64.0);
            if let Some(i) = s.session().doc.find_layer_index(id) {
                s.select_layer(i);
            }
            s.show_panel(super::Panel::Character);
        }),
        ("character_next_text", |s| {
            s.select_layer(0);
            s.show_panel(super::Panel::Character);
        }),
        ("character_no_font", |s| {
            s.panels.character.search.0 = rune::TextEdit::new("zzz");
            s.show_panel(super::Panel::Character);
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Edit;

    #[test]
    fn a_change_of_the_style_is_one_undo_step() {
        let mut s = AppState::new(true);
        let id = s.session_mut().add_type_layer("Text".into(), 40, 40, 32.0);
        let i = s.session().doc.find_layer_index(id).unwrap();
        s.select_layer(i);
        let (steps, before) = (s.session().past.len(), s.session().type_specs[&id].size_px);
        s.edit_type("Font Size", Edit::Begin, |t| t.size_px = 40.0);
        for v in [50.0, 60.0, 70.0] {
            s.edit_type("Font Size", Edit::Change, move |t| t.size_px = v);
        }
        s.edit_type("Font Size", Edit::End, |t| t.size_px = 70.0);
        assert_eq!((s.session().type_specs[&id].size_px, s.session().past.len()), (70.0, steps + 1));
        s.cmd("edit.undo");
        assert_eq!(s.session().type_specs[&id].size_px, before);
    }

    #[test]
    fn the_search_finds_a_part_of_a_name() {
        assert_eq!(matches("").len(), FONTS.len());
        assert_eq!(matches(" MONO "), [3]);
        assert!(matches("zzz").is_empty());
    }

    #[test]
    fn the_case_of_letters_changes() {
        assert_eq!(with_case("open the LIGHT's door", 0), "OPEN THE LIGHT'S DOOR");
        assert_eq!(with_case("Open ÉTÉ", 1), "open été");
        assert_eq!(with_case("open the LIGHT's door", 2), "Open The Light's Door");
    }
}
