//! The window for a new document: common sizes as cards, and all values at the right side.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rune::{El, TextEdit, col, el, row, text};
use serde_json::json;

use super::path::{bytes_label, edit_of, select_list, stem, text_field};
use super::preferences::{Unit, UsedSize};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Edit, Look, Num, Ui, icons, measure};

/// The largest side of a document in the engine.
const MAX_SIDE: f64 = 16384.0;

struct Preset {
    name: &'static str,
    w: f64,
    h: f64,
    unit: Unit,
    ppi: f64,
}

const fn px(name: &'static str, w: f64, h: f64) -> Preset {
    Preset { name, w, h, unit: Unit::Px, ppi: 72.0 }
}

const fn print(name: &'static str, w: f64, h: f64, unit: Unit) -> Preset {
    Preset { name, w, h, unit, ppi: 300.0 }
}

const CATEGORIES: [&str; 6] = ["Recent", "Photo", "Print", "Web", "Mobile", "Film and video"];

const PHOTO: &[Preset] = &[
    print("4 × 6 in", 6.0, 4.0, Unit::In),
    print("5 × 7 in", 7.0, 5.0, Unit::In),
    print("8 × 10 in", 8.0, 10.0, Unit::In),
    print("10 × 15 cm", 15.0, 10.0, Unit::Cm),
    print("13 × 18 cm", 18.0, 13.0, Unit::Cm),
    print("20 × 30 cm", 20.0, 30.0, Unit::Cm),
    Preset { name: "24 megapixels", w: 6000.0, h: 4000.0, unit: Unit::Px, ppi: 300.0 },
    Preset { name: "12 megapixels", w: 4032.0, h: 3024.0, unit: Unit::Px, ppi: 300.0 },
    Preset { name: "Square", w: 2048.0, h: 2048.0, unit: Unit::Px, ppi: 300.0 },
];
const PRINT: &[Preset] = &[
    print("A4", 210.0, 297.0, Unit::Mm),
    print("A3", 297.0, 420.0, Unit::Mm),
    print("A5", 148.0, 210.0, Unit::Mm),
    print("Letter", 8.5, 11.0, Unit::In),
    print("Legal", 8.5, 14.0, Unit::In),
    print("Tabloid", 11.0, 17.0, Unit::In),
    print("Postcard A6", 148.0, 105.0, Unit::Mm),
    print("Business card", 85.0, 55.0, Unit::Mm),
    Preset { name: "Poster A2", w: 420.0, h: 594.0, unit: Unit::Mm, ppi: 150.0 },
];
const WEB: &[Preset] = &[
    px("Full HD", 1920.0, 1080.0),
    px("Laptop", 1440.0, 900.0),
    px("Large screen", 2560.0, 1440.0),
    px("Square post", 1080.0, 1080.0),
    px("Portrait post", 1080.0, 1350.0),
    px("Story", 1080.0, 1920.0),
    px("Link preview", 1200.0, 630.0),
    px("Wide banner", 1500.0, 500.0),
    px("Icon", 512.0, 512.0),
];
const MOBILE: &[Preset] = &[
    px("Phone", 1179.0, 2556.0),
    px("Large phone", 1290.0, 2796.0),
    px("Phone, 20:9", 1080.0, 2400.0),
    px("Small phone", 750.0, 1334.0),
    px("Tablet", 1640.0, 2360.0),
    px("Large tablet", 2048.0, 2732.0),
    px("Tablet, 16:10", 1600.0, 2560.0),
    px("Watch", 416.0, 496.0),
    px("App icon", 1024.0, 1024.0),
];
const VIDEO: &[Preset] = &[
    px("HD 1080p", 1920.0, 1080.0),
    px("UHD 4K", 3840.0, 2160.0),
    px("DCI 4K", 4096.0, 2160.0),
    px("HD 720p", 1280.0, 720.0),
    px("Vertical video", 1080.0, 1920.0),
    px("Wide screen 2K", 2048.0, 858.0),
    px("DCI 2K", 2048.0, 1080.0),
    px("Classic 4:3", 1440.0, 1080.0),
    px("UHD 8K", 7680.0, 4320.0),
];

fn presets(category: usize) -> &'static [Preset] {
    match category {
        1 => PHOTO,
        2 => PRINT,
        3 => WEB,
        4 => MOBILE,
        5 => VIDEO,
        _ => &[],
    }
}

/// Name in the list and command of the engine.
const MODES: [(&str, &str); 4] =
    [("RGB color", ""), ("CMYK color", "image.mode.cmyk"), ("Lab color", "image.mode.lab"), ("Grayscale", "image.mode.grayscale")];
const DEPTHS: [(&str, &str); 3] =
    [("8 bits per channel", ""), ("16 bits per channel", "image.mode.16BitsPerChannel"), ("32 bits per channel", "image.mode.32BitsPerChannel")];
const BACKGROUNDS: [&str; 4] = ["Transparent", "White", "Black", "Background color"];
/// The command that makes an artboard. The area of the engine that has it can have one of two names.
const ARTBOARD: [&str; 2] = ["layer.artboard.new", commands::ARTBOARD_NEW];

fn artboard_command() -> Option<&'static str> {
    ARTBOARD.into_iter().find(|id| commands::exists(id))
}

pub struct NewDocument {
    category: usize,
    preset: Option<usize>,
    name: TextEdit,
    /// Width and height in `unit`.
    size: [f64; 2],
    unit: Unit,
    ppi: f64,
    mode: usize,
    depth: usize,
    background: usize,
    artboard: bool,
}

pub fn open(st: &mut AppState) {
    let n = st.docs.iter().filter(|d| d.session.title.starts_with("Untitled")).count();
    let name = if n == 0 || st.home { "Untitled".to_string() } else { format!("Untitled {}", n + 1) };
    let mut d = NewDocument {
        category: if st.settings.sizes.is_empty() { 1 } else { 0 },
        preset: None,
        name: TextEdit::new(name),
        size: [1920.0, 1080.0],
        unit: Unit::Px,
        ppi: 72.0,
        mode: 0,
        depth: 0,
        background: 1,
        artboard: false,
    };
    if let Some(s) = st.settings.sizes.first() {
        d.use_size(s.w, s.h, s.unit, s.ppi);
        d.preset = Some(0);
    } else {
        d.set_unit(st.settings.unit);
    }
    st.open_dialog(d);
}

impl NewDocument {
    fn use_size(&mut self, w: f64, h: f64, unit: Unit, ppi: f64) {
        (self.size, self.unit, self.ppi) = ([w, h], unit, ppi);
    }

    /// The size in pixels, before the limits of the engine.
    fn pixels(&self) -> [f64; 2] {
        self.size.map(|v| (v * self.unit.pixels(self.ppi)).round().max(1.0))
    }

    fn fits(&self) -> bool {
        self.pixels().iter().all(|v| *v <= MAX_SIDE)
    }

    fn set_unit(&mut self, unit: Unit) {
        let k = self.unit.pixels(self.ppi) / unit.pixels(self.ppi);
        let places = 10f64.powi(unit.decimals() as i32);
        self.size = self.size.map(|v| ((v * k * places).round() / places).max(1.0 / places));
        self.unit = unit;
    }

    fn list_len(&self, ui: &Ui) -> usize {
        if self.category == 0 { ui.s.settings.sizes.len() } else { presets(self.category).len() }
    }

    /// One card: a drawing of the proportions, the name and the size.
    fn card(&self, ui: &Ui, i: usize, name: &str, size_px: [f64; 2], detail: &str) -> El {
        let t = ui.t;
        let on = self.preset == Some(i);
        let k = (72.0 / size_px[0]).min(56.0 / size_px[1]);
        let (w, h) = ((size_px[0] * k).round().max(3.0) as f32, (size_px[1] * k).round().max(3.0) as f32);
        let drawing = el().size(w, h).radius(2.0).fill(if on { t.selection } else { t.control }).border(1.0, if on { t.accent } else { t.text3 });
        col()
            .key(format!("new-preset-{i}"))
            .role("option")
            .size(CARD_W, CARD_H)
            .radius(size::R_BUTTON)
            .fill(if on { t.press } else { rune::Color::TRANSPARENT })
            .border(1.0, if on { t.accent } else { t.line })
            .hover(if on { t.press } else { t.hover })
            .hit()
            .on_press(move |st: &mut AppState| {
                st.commit_typing();
                st.with_dialog::<NewDocument>(|d, st| d.pick(st, i));
            })
            .child(row().w_full().h(CARD_H - 46.0).center().child(drawing))
            .child(row().w_full().h(18.0).center().child(text(measure::fit(name, CARD_W - 12.0, 12.0, 500.0)).font(TY_MED).color(t.text)))
            .child(row().w_full().h(16.0).center().child(text(measure::fit(detail, CARD_W - 12.0, 11.0, 450.0)).font(TY_SMALL).color(t.text3)))
    }

    fn pick(&mut self, st: &AppState, i: usize) {
        if self.category == 0 {
            let Some(s) = st.settings.sizes.get(i) else { return };
            self.use_size(s.w, s.h, s.unit, s.ppi);
        } else {
            let Some(p) = presets(self.category).get(i) else { return };
            self.use_size(p.w, p.h, p.unit, p.ppi);
        }
        self.preset = Some(i);
    }

    fn cards(&self, ui: &Ui) -> El {
        let label = |w: f64, h: f64, u: Unit| format!("{} × {} {}", plain(w, u), plain(h, u), u.short());
        let n = self.list_len(ui);
        if n == 0 {
            return ui.empty("No recent sizes", "Sizes that you use for a new document are kept here.", None);
        }
        let mut out = col().w(3.0 * CARD_W + 2.0 * GAP).gap(GAP);
        for start in (0..n).step_by(3) {
            let mut line = row().gap(GAP);
            for i in start..(start + 3).min(n) {
                line = line.child(if self.category == 0 {
                    let s = &ui.s.settings.sizes[i];
                    let k = s.unit.pixels(s.ppi);
                    self.card(ui, i, &label(s.w, s.h, s.unit), [s.w * k, s.h * k], &format!("{} ppi", plain(s.ppi, Unit::Mm)))
                } else {
                    let p = &presets(self.category)[i];
                    let k = p.unit.pixels(p.ppi);
                    self.card(ui, i, p.name, [p.w * k, p.h * k], &label(p.w, p.h, p.unit))
                });
            }
            out = out.child(line);
        }
        out
    }

    fn fields(&self, ui: &Ui) -> El {
        let t = ui.t;
        let name = |s: &str| row().h(18.0).items_center().child(text(s.to_string()).font(TY).color(t.text2));
        let max = MAX_SIDE / self.unit.pixels(self.ppi);
        let step = if self.unit == Unit::Px { 10.0 } else { 0.1 };
        let side = |key: &'static str, label: &str, i: usize| {
            let n = Num::new(self.size[i] as f32, 10f32.powi(-(self.unit.decimals() as i32)), max.max(1.0) as f32, self.unit.short())
                .step(step, self.unit.decimals());
            ui.num_field(key, label, n, 92.0, move |st: &mut AppState, v, phase| {
                if phase != Edit::Begin {
                    st.with_dialog::<NewDocument>(|d, _| (d.size[i], d.preset) = (v as f64, None));
                }
            })
        };
        let portrait = self.size[1] >= self.size[0];
        let turn = |want_portrait: bool| {
            move |st: &mut AppState| {
                st.with_dialog::<NewDocument>(|d, _| {
                    if (d.size[1] >= d.size[0]) != want_portrait || d.size[0] == d.size[1] {
                        d.size.swap(0, 1);
                    }
                })
            }
        };
        let page = |w: f32, h: f32, on: bool| el().size(w, h).radius(1.5).border(1.5, if on { t.text } else { t.text3 });
        let orient = |key: &str, help: &str, w: f32, h: f32, on: bool| {
            row()
                .key(key.to_string())
                .role("radio")
                .size(24.0, 24.0)
                .radius(size::R_FIELD)
                .center()
                .fill(if on { t.press } else { rune::Color::TRANSPARENT })
                .hover(t.hover)
                .hit()
                .help(help.to_string())
                .child(page(w, h, on))
        };
        let ppi = Num::new(self.ppi as f32, 1.0, 9600.0, "ppi").step(1.0, 1);
        col()
            .w(SIDE)
            .gap(4.0)
            .child(name("Name"))
            .child(text_field(ui, "new-name", &self.name, "Untitled", SIDE, |st| edit_of(st, |d: &mut NewDocument| &mut d.name)))
            .child(ui.gap(6.0))
            .child(row().w(SIDE).items_center().justify_between().child(name("Size")).child(ui.select_field("new-unit", self.unit.name(), 112.0)))
            .child(
                row()
                    .w(SIDE)
                    .h(28.0)
                    .gap(8.0)
                    .items_center()
                    .child(side("new-width", "W", 0))
                    .child(ui.icon_btn_sm("new-swap", &icons::SWAP, "Swap width and height", Look::Idle).on_press(|st: &mut AppState| {
                        st.commit_typing();
                        st.with_dialog::<NewDocument>(|d, _| d.size.swap(0, 1));
                    }))
                    .child(side("new-height", "H", 1)),
            )
            .child(
                ui.prop_row(
                    "Orientation",
                    row()
                        .gap(4.0)
                        .child(orient("new-portrait", "Portrait", 11.0, 15.0, portrait).on_press(turn(true)))
                        .child(orient("new-landscape", "Landscape", 15.0, 11.0, !portrait).on_press(turn(false))),
                ),
            )
            .child(ui.prop_row(
                "Resolution",
                ui.num_field("new-ppi", "", ppi, 112.0, |st: &mut AppState, v, phase| {
                    if phase != Edit::Begin {
                        st.with_dialog::<NewDocument>(|d, _| (d.ppi, d.preset) = (v as f64, None));
                    }
                }),
            ))
            .child(row().w(SIDE).h(9.0).items_center().child(ui.hr()))
            .child(ui.prop_row("Color mode", ui.select_field("new-mode", MODES[self.mode].0, 136.0)))
            .child(ui.prop_row("Bit depth", ui.select_field("new-depth", DEPTHS[self.depth].0, 136.0)))
            .child(ui.prop_row("Background", ui.select_field("new-background", BACKGROUNDS[self.background], 136.0)))
            .child(if artboard_command().is_some() {
                ui.switch_row("new-artboard", "Artboard", self.artboard, |st: &mut AppState, on| {
                    st.with_dialog::<NewDocument>(|d, _| d.artboard = on)
                })
            } else {
                el().size(1.0, 1.0)
            })
    }

    /// Makes the document. The engine does all work.
    fn build(&self, st: &AppState) -> Result<StudioSession, String> {
        let [w, h] = self.pixels();
        if !self.fits() {
            return Err(format!("The largest size is {MAX_SIDE} × {MAX_SIDE} px. Use a smaller size or a lower resolution."));
        }
        let title = stem(&self.name.text);
        let old = st.session();
        let mut s = StudioSession::new_blank(title.clone(), 1, 1, Rgba8::transparent());
        (s.foreground, s.background) = (old.foreground, old.background);
        let bg = ["transparent", "white", "black", "transparent"][self.background];
        let ppi = self.ppi.round().clamp(1.0, 9600.0) as u32;
        s.dispatch("file.new", &json!({"width": w as u32, "height": h as u32, "bg": bg, "ppi": ppi, "title": title.clone()}))?;
        s.doc.ppi = ppi;
        if self.background == 3 {
            let c = s.background;
            for l in &mut s.doc.layers {
                l.pixels.fill_all(c);
            }
        }
        for id in [MODES[self.mode].1, DEPTHS[self.depth].1] {
            if !id.is_empty() {
                s.dispatch(id, &json!({}))?;
            }
        }
        if self.artboard
            && let Some(id) = artboard_command()
        {
            s.dispatch(id, &json!({"x": 0, "y": 0, "w": w as u32, "h": h as u32, "width": w as u32, "height": h as u32, "name": "Artboard 1"}))?;
        }
        s.title = title;
        s.path = None;
        s.past.clear();
        s.future.clear();
        s.history_labels = vec!["New document".into()];
        s.dirty = false;
        Ok(s)
    }
}

/// A number without zeros at the end.
fn plain(v: f64, unit: Unit) -> String {
    let s = format!("{v:.*}", unit.decimals() as usize);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// The frame of the window adds the space at the sides.
const W: f32 = 728.0;
const H: f32 = 468.0;
const CARD_W: f32 = 148.0;
const CARD_H: f32 = 128.0;
const GAP: f32 = 12.0;
const SIDE: f32 = 224.0;
const SIDE_X: f32 = W - SIDE;

impl Dialog for NewDocument {
    fn title(&self, _st: &AppState) -> String {
        "New document".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: H }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let mut tabs = row().role("tablist").gap(2.0);
        for (i, name) in CATEGORIES.iter().enumerate() {
            let on = i == self.category;
            let mut b = row()
                .key(format!("new-category-{i}"))
                .role("tab")
                .h(26.0)
                .px(9.0)
                .radius(size::R_BUTTON)
                .center()
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.commit_typing();
                    st.with_dialog::<NewDocument>(|d, _| (d.category, d.preset) = (i, None));
                })
                .child(text(*name).font(if on { TY_MED } else { TY }).color(if on { t.text } else { t.text2 }));
            if on {
                b = b.fill(t.press);
            }
            tabs = tabs.child(b);
        }
        let cards_w = 3.0 * CARD_W + 2.0 * GAP;
        let mut out = el()
            .size(W, H)
            .child(tabs.absolute(0.0, 0.0))
            .child(col().key("new-presets").role("listbox").absolute(0.0, 40.0).size(cards_w + 10.0, H - 40.0).scroll(scroll()).child(self.cards(ui)))
            .child(el().absolute(SIDE_X - 20.0, 0.0).size(1.0, H).fill(t.line))
            .child(self.fields(ui).absolute(SIDE_X, 0.0));

        let [w, h] = self.pixels();
        let info = if self.fits() {
            let depth = [1.0, 2.0, 4.0][self.depth];
            format!("{w} × {h} px, {} in memory", bytes_label((w * h * 4.0 * depth) as usize))
        } else {
            format!("{w} × {h} px is too large. The limit is {MAX_SIDE} px.")
        };
        out = out.child(row().absolute(SIDE_X, H - 22.0).child(text(info).font(TY_SMALL).color(if self.fits() { t.text3 } else { t.danger })));

        let names = |list: &[(&str, &str)]| list.iter().map(|m| m.0.to_string()).collect::<Vec<_>>();
        let units: Vec<String> = Unit::ALL.iter().map(|u| u.name().to_string()).collect();
        let area = [W, H];
        // The positions follow from the rows of `fields`: 4 px gaps, 18 px names, 28 px fields and 32 px rows.
        let right = |w: f32| SIDE_X + SIDE - w;
        let lists = [
            select_list(ui, "new-unit", &units, Unit::ALL.iter().position(|u| *u == self.unit), [right(112.0), 62.0], 112.0, area, |st, i| {
                st.with_dialog::<NewDocument>(|d, _| d.set_unit(Unit::ALL[i]));
            }),
            select_list(ui, "new-mode", &names(&MODES), Some(self.mode), [right(136.0), 209.0], 136.0, area, |st, i| {
                st.with_dialog::<NewDocument>(|d, _| d.mode = i);
            }),
            select_list(ui, "new-depth", &names(&DEPTHS), Some(self.depth), [right(136.0), 245.0], 136.0, area, |st, i| {
                st.with_dialog::<NewDocument>(|d, _| d.depth = i);
            }),
            select_list(ui, "new-background", &BACKGROUNDS.map(String::from), Some(self.background), [right(136.0), 281.0], 136.0, area, |st, i| {
                st.with_dialog::<NewDocument>(|d, _| d.background = i);
            }),
        ];
        for l in lists.into_iter().flatten() {
            out = out.child(l);
        }
        out
    }

    fn confirm_label(&self) -> &str {
        "Create"
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        self.fits()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        match self.build(st) {
            Ok(s) => {
                st.settings.note_size(UsedSize { w: self.size[0], h: self.size[1], unit: self.unit, ppi: self.ppi });
                crate::prefs::save(st);
                st.add_doc(s);
                true
            }
            Err(e) => {
                st.error(e);
                false
            }
        }
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn at(st: &mut AppState, category: usize, preset: usize) {
        open(st);
        st.with_dialog::<NewDocument>(|d, st| {
            d.category = category;
            d.pick(st, preset);
        });
    }
    vec![
        ("new-document", |st| at(st, 1, 0)),
        ("new-document-print", |st| {
            at(st, 2, 0);
            st.controls.open_select = Some("new-mode".into());
        }),
        ("new-document-mobile", |st| at(st, 4, 1)),
        ("new-document-recent", |st| at(st, 0, 0)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::{BitDepth, ColorMode};

    #[test]
    fn create_makes_a_document_with_all_values() {
        let mut st = AppState::new(true);
        let before = st.docs.len();
        open(&mut st);
        st.with_dialog::<NewDocument>(|d, _| {
            d.name.text = "Poster".into();
            d.use_size(10.0, 5.0, Unit::Cm, 254.0);
            (d.mode, d.depth, d.background) = (1, 1, 1);
        });
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!((st.docs.len(), st.active), (before + 1, before));
        let s = st.session();
        assert_eq!((s.doc.w, s.doc.h, s.doc.ppi), (1000, 500, 254));
        assert_eq!((s.color_mode, s.bit_depth), (ColorMode::Cmyk, BitDepth::U16));
        assert_eq!((s.title.as_str(), s.dirty, s.can_undo(), s.path.is_none()), ("Poster", false, false, true));
        assert_eq!(s.doc.layers[0].pixels.get_pixel(3, 3), Rgba8::white());
        assert_eq!(st.settings.sizes[0], UsedSize { w: 10.0, h: 5.0, unit: Unit::Cm, ppi: 254.0 });
    }

    #[test]
    fn cancel_makes_no_document() {
        let mut st = AppState::new(true);
        let before = (st.docs.len(), st.session().past.len());
        open(&mut st);
        st.cancel_dialog();
        assert_eq!((st.docs.len(), st.session().past.len()), before);
        assert!(st.settings.sizes.is_empty());
    }

    #[test]
    fn the_first_document_replaces_the_start_screen() {
        let mut st = AppState::new(true);
        st.close_doc(0);
        assert!(st.home);
        open(&mut st);
        st.with_dialog::<NewDocument>(|d, _| d.background = 0);
        st.confirm_dialog();
        assert!(!st.home);
        assert_eq!(st.docs.len(), 1);
        assert_eq!(st.session().doc.layers[0].pixels.get_pixel(0, 0).a, 0);
    }

    #[test]
    fn a_change_of_the_unit_keeps_the_size_in_pixels() {
        let mut st = AppState::new(true);
        open(&mut st);
        st.with_dialog::<NewDocument>(|d, _| {
            d.use_size(3000.0, 2000.0, Unit::Px, 300.0);
            for u in [Unit::In, Unit::Cm, Unit::Mm, Unit::Pt, Unit::Px] {
                d.set_unit(u);
                let [w, h] = d.pixels();
                assert!((w - 3000.0).abs() <= 2.0 && (h - 2000.0).abs() <= 2.0, "{u:?} {w} {h}");
            }
        });
    }

    #[test]
    fn a_size_above_the_limit_cannot_be_created() {
        let mut st = AppState::new(true);
        open(&mut st);
        st.with_dialog::<NewDocument>(|d, _| d.use_size(200.0, 10.0, Unit::Cm, 300.0));
        let d = st.dialog.as_ref().unwrap();
        assert!(!d.can_confirm(&st));
        st.confirm_dialog();
        assert!(st.dialog.is_some());
        assert_eq!(st.docs.len(), 1);
    }

    #[test]
    fn all_presets_are_inside_the_limits_and_have_unique_names() {
        for c in 1..CATEGORIES.len() {
            let mut seen = std::collections::HashSet::new();
            for p in presets(c) {
                assert!(seen.insert(p.name));
                let k = p.unit.pixels(p.ppi);
                assert!(p.w * k <= MAX_SIDE && p.h * k <= MAX_SIDE, "{}", p.name);
            }
        }
    }
}
