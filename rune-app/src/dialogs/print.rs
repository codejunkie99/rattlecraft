//! The window for printing.
//!
//! The engine describes the parameters of its print commands, and it draws the page. The window shows the parameters in
//! groups and gives all of them to the engine, so the preview and the result use the same values.

use std::path::PathBuf;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::SaveRequest;
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec, Unit as ParamUnit};
use rune::{El, SurfaceFit, TextEdit, col, el, row, text};
use serde_json::{Map, Value, json};

use super::export::spoken;
use super::path::{check_name, default_folder, edit_of, file_name, folder_field, folder_of, stem, text_field};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::render;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Edit, Look, Num, Ui, icons, measure};

const PREVIEW: &str = "file.print.preview";
/// Name of the kind of print, and the command of the engine.
const KINDS: [(&str, &str); 3] = [("Page", "file.print"), ("Tiles", "file.printTiles"), ("Separations", "file.export.separations")];

/// The parameters in the order of the window. A parameter that the engine does not have is not shown.
const GROUPS: [(&str, &[&str]); 6] = [
    ("Printer", &["sides", "colorMode", "hold"]),
    ("Paper", &["paper", "paperWidth", "paperHeight", "orientation", "units"]),
    ("Position and size", &["area", "scaleMode", "scale", "printWidth", "printHeight", "pagesWide", "overlap", "position", "x", "y"]),
    ("Margins", &["marginTop", "marginRight", "marginBottom", "marginLeft"]),
    ("Marks", &["cornerCropMarks", "centerCropMarks", "registrationMarks", "colorBars", "labels", "description", "markOffset", "bleed"]),
    (
        "Color and output",
        &[
            "colorSpace",
            "outputIntent",
            "bitDepth",
            "transparency",
            "compression",
            "quality",
            "screen",
            "deviceResolution",
            "frequency",
            "dotShape",
            "inkLimit",
            "negative",
            "emulsionDown",
        ],
    ),
];
/// The command that changes the colors to a profile, and its parameters.
const CONVERT: &str = "edit.convertToProfile";
const PROFILE: &str = "profile";
const INTENT: &str = "intent";
const BLACK: &str = "blackPointCompensation";
/// Parameters that are lengths. They change when the unit changes.
const LENGTHS: [&str; 14] = [
    "paperWidth",
    "paperHeight",
    "marginTop",
    "marginRight",
    "marginBottom",
    "marginLeft",
    "x",
    "y",
    "printWidth",
    "printHeight",
    "bleed",
    "markOffset",
    "borderWidth",
    "overlap",
];

const W: f32 = 828.0;
const H: f32 = 560.0;
const SIDE: f32 = 288.0;
const VIEW: [f32; 2] = [W - SIDE - 34.0, H - 40.0];
const FAST: Duration = Duration::from_millis(80);

/// Points in one unit of length.
fn points(unit: &str) -> Option<f64> {
    Some(match unit {
        "in" | "inch" | "inches" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "pt" | "points" => 1.0,
        "pica" | "picas" | "pc" => 12.0,
        _ => return None,
    })
}

pub struct Print {
    kind: usize,
    values: Map<String, Value>,
    /// Names of the printers. The first line of the list is the PDF file.
    printers: Vec<String>,
    target: usize,
    copies: u32,
    name: TextEdit,
    folder: TextEdit,
    page: usize,
    pages: usize,
    picture: Result<Surface, String>,
    notes: Vec<String>,
    asked: Option<PathBuf>,
    wait: Option<Instant>,
    /// True if the application changes the colors to the profile of the printer.
    managed: bool,
    /// Profile, rendering intent and black point compensation.
    color: Map<String, Value>,
    /// The document with the colors of the profile. It is made again when the color values change.
    converted: Option<StudioSession>,
}

fn spec(id: &str, key: &str) -> Option<&'static ParamSpec> {
    commands::params(id).iter().find(|p| p.key == key)
}

/// The usual color values. "File" needs a second path, so the window does not offer it.
fn usual_colors() -> Map<String, Value> {
    let mut m = Map::new();
    for key in [PROFILE, INTENT, BLACK] {
        match spec(CONVERT, key).map(|p| p.kind) {
            Some(ParamKind::Choice { options, default }) => m.insert(key.into(), json!(options[default])),
            Some(ParamKind::Bool { default }) => m.insert(key.into(), json!(default)),
            _ => None,
        };
    }
    m
}

fn change_color(st: &mut AppState, key: &'static str, v: Value) {
    change(st, Edit::End, |d| {
        d.color.insert(key.into(), v);
        d.converted = None;
    });
}

/// A line for an option that has no effect now, with the reason.
fn off(ui: &Ui, name: &str, reason: &str) -> El {
    row().w(SIDE).h(24.0).items_center().justify_between().child(text(name.to_string()).font(TY).color(ui.t.text3)).child(ui.hint(reason))
}

fn list_printers(st: &mut AppState) -> (Vec<String>, Option<usize>) {
    if !commands::exists("file.print.printers") || st.headless {
        return (Vec::new(), None);
    }
    // Without a print system on the computer, only the PDF file is possible.
    let Ok(v) = st.session_mut().dispatch("file.print.printers", &json!({})) else { return (Vec::new(), None) };
    let list = v["printers"].as_array().cloned().unwrap_or_default();
    let names: Vec<String> = list.iter().filter_map(|p| p["name"].as_str().map(String::from)).collect();
    let usual = list.iter().position(|p| p["default"] == true);
    (names, usual)
}

pub fn open(st: &mut AppState) {
    if st.home {
        return;
    }
    let (printers, usual) = list_printers(st);
    let mut d = Print {
        kind: 0,
        values: Map::new(),
        printers,
        target: usual.map_or(0, |i| i + 1),
        copies: 1,
        name: TextEdit::new(stem(&st.session().title)),
        folder: TextEdit::new(default_folder(st).display().to_string()),
        page: 1,
        pages: 1,
        picture: Err(String::new()),
        notes: Vec::new(),
        asked: None,
        wait: None,
        managed: false,
        color: usual_colors(),
        converted: None,
    };
    d.load(st.settings.unit.short());
    d.refresh(st.session_mut());
    st.open_dialog(d);
}

fn change(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut Print)) {
    if phase == Edit::Begin {
        return;
    }
    st.with_dialog::<Print>(|d, st| {
        f(d);
        d.asked = None;
        if phase == Edit::End || d.wait.is_none_or(|t| Instant::now() >= t) {
            d.refresh(st.session_mut());
        }
    });
}

impl Print {
    fn id(&self) -> &'static str {
        KINDS[self.kind].1
    }

    fn is(&self, key: &str, value: &str) -> bool {
        self.values.get(key).and_then(Value::as_str) == Some(value)
    }

    fn on(&self, key: &str) -> bool {
        self.values.get(key).and_then(Value::as_bool) == Some(true)
    }

    /// Takes the usual values of the engine and changes the lengths to `unit`.
    fn load(&mut self, unit: &str) {
        self.values.clear();
        for p in commands::params(self.id()) {
            let v = match p.kind {
                ParamKind::Int { default, .. } => json!(default),
                ParamKind::Float { default, .. } => json!(default),
                ParamKind::Bool { default } => json!(default),
                ParamKind::Choice { options, default } => json!(options[default]),
                _ => continue,
            };
            if GROUPS.iter().any(|(_, keys)| keys.contains(&p.key)) {
                self.values.insert(p.key.into(), v);
            }
        }
        if let Some(ParamSpec { kind: ParamKind::Choice { options, .. }, .. }) = spec(self.id(), "units")
            && let Some(u) = options.iter().find(|o| **o == unit)
        {
            self.set_unit(u);
        }
    }

    fn set_unit(&mut self, unit: &str) {
        let old = self.values.get("units").and_then(Value::as_str).and_then(points);
        let (Some(old), Some(new)) = (old, points(unit)) else { return };
        for key in LENGTHS {
            if let Some(v) = self.values.get(key).and_then(Value::as_f64) {
                self.values.insert(key.into(), json!((v * old / new * 1000.0).round() / 1000.0));
            }
        }
        self.values.insert("units".into(), json!(unit));
    }

    /// True if the parameter has an effect with the other values.
    fn used(&self, key: &str) -> bool {
        match key {
            "paperWidth" | "paperHeight" => self.is("paper", "custom"),
            "scale" => self.is("scaleMode", "percent"),
            "printWidth" | "printHeight" => self.is("scaleMode", "size"),
            "x" | "y" => self.is("position", "custom"),
            "sides" | "colorMode" | "hold" => self.target > 0,
            "markOffset" => ["cornerCropMarks", "centerCropMarks", "registrationMarks", "colorBars"].iter().any(|k| self.on(k)),
            "quality" => self.is("compression", "jpeg"),
            "deviceResolution" | "frequency" | "dotShape" => self.is("screen", "halftone"),
            _ => true,
        }
    }

    fn params(&self) -> Map<String, Value> {
        self.values.iter().filter(|(k, _)| self.used(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Asks the engine for a picture of the page.
    fn refresh(&mut self, s: &mut StudioSession) {
        let start = Instant::now();
        self.picture = self.draw(s);
        let used = start.elapsed();
        self.wait = (used > FAST).then(|| Instant::now() + used * 2);
    }

    /// The document for the output. If the application manages the colors, it is a copy with the colors of the profile, so
    /// the open document stays the same. None means the open document.
    fn output(&mut self, s: &StudioSession) -> Result<Option<StudioSession>, String> {
        // Plates use the press profile of the color settings.
        if !self.managed || self.kind == 2 {
            return Ok(None);
        }
        if let Some(copy) = self.converted.take() {
            return Ok(Some(copy));
        }
        let none = json!({});
        let data = s.encode_document(&SaveRequest { ext: "rcraft", quality: 100, scale_pct: 100, params: &none })?;
        let mut copy = StudioSession::new_blank("", 1, 1, Rgba8::white());
        copy.open_bytes("print.rcraft", &data, None)?;
        copy.title = s.title.clone();
        let mut p = self.color.clone();
        p.insert("flatten".into(), json!(true));
        copy.dispatch(CONVERT, &Value::Object(p))?;
        Ok(Some(copy))
    }

    fn draw(&mut self, s: &mut StudioSession) -> Result<Surface, String> {
        self.notes.clear();
        let mut copy = self.output(s)?;
        let picture = self.draw_page(copy.as_mut().unwrap_or(s));
        self.converted = copy;
        picture
    }

    fn draw_page(&mut self, s: &mut StudioSession) -> Result<Surface, String> {
        if !commands::exists(PREVIEW) {
            return Err("This version of the engine has no picture of the page.".into());
        }
        // The engine writes the picture into a file.
        let file = rattlecraft_engine::studio5::clock::temp_dir().join(format!(
            "rattlecraft-print-{}-{:?}.png",
            rattlecraft_engine::studio5::clock::process_id(),
            std::thread::current().id()
        ));
        let mut p = self.params();
        // The engine draws no separate plates here. The page has the same layout.
        let command = if self.kind == 2 { KINDS[0].1 } else { self.id() };
        if self.kind == 2 {
            p.retain(|k, _| spec(command, k).is_some());
        }
        p.insert("command".into(), json!(command));
        p.insert("page".into(), json!(self.page));
        p.insert("maxWidth".into(), json!(VIEW[0] as u32 * 2));
        p.insert("maxHeight".into(), json!(VIEW[1] as u32 * 2));
        p.insert("showMargins".into(), json!(true));
        p.insert("path".into(), json!(file.display().to_string()));
        let out = match s.dispatch(PREVIEW, &Value::Object(p)) {
            Ok(v) => v,
            // Other values can give fewer pages.
            Err(_) if self.page > 1 => {
                self.page = 1;
                return self.draw_page(s);
            }
            Err(e) => return Err(e),
        };
        let n = out["pages"].as_u64().or_else(|| out["pages"].as_array().map(|a| a.len() as u64)).unwrap_or(1);
        self.pages = n.max(1) as usize;
        self.notes = out["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect();
        let data = crate::platform::read(&file).map_err(|e| format!("The picture of the page cannot be read. {e}"));
        let _ = crate::platform::remove(&file);
        let mut page = StudioSession::new_blank("", 1, 1, Rgba8::white());
        page.open_bytes("page.png", &data?, None)?;
        Ok(page.composite_output())
    }

    fn file(&self) -> Result<PathBuf, String> {
        let folder = folder_of(&self.folder.text);
        if !crate::platform::is_dir(&folder) {
            return Err("This folder does not exist. Choose another folder.".into());
        }
        let name = check_name(&self.name.text)?;
        let base = name.strip_suffix(".pdf").unwrap_or(&name);
        Ok(folder.join(format!("{base}.pdf")))
    }

    // ---- View ----

    fn preview(&self, ui: &Ui) -> El {
        let t = ui.t;
        let area = el().key("print-preview").size(VIEW[0], VIEW[1]).radius(size::R_BUTTON).clip_rounded(size::R_BUTTON).fill(t.stage);
        match &self.picture {
            Ok(p) => {
                let k = ((VIEW[0] - 32.0) / p.w.max(1) as f32).min((VIEW[1] - 32.0) / p.h.max(1) as f32);
                let (w, h) = ((p.w as f32 * k).round(), (p.h as f32 * k).round());
                area.child(
                    el().absolute(((VIEW[0] - w) * 0.5).round(), ((VIEW[1] - h) * 0.5).round())
                        .size(w, h)
                        .shadow(4.0, 16.0, t.shadow)
                        .pixels_fit(&render::surface_pixels(p), SurfaceFit::Fill),
                )
            }
            Err(e) => area.child(
                col()
                    .absolute(24.0, VIEW[1] * 0.4)
                    .w(VIEW[0] - 48.0)
                    .gap(6.0)
                    .items_center()
                    .child(text("No picture of the page").font(TY_MED).color(t.text))
                    .child(ui.paragraph(format!("{e} Change the values at the right side."), VIEW[0] - 120.0)),
            ),
        }
    }

    fn facts(&self, ui: &Ui) -> El {
        let t = ui.t;
        let turn = |key: &str, ic: &'static rune::Icon, name: &str, to: usize| {
            let works = to >= 1 && to <= self.pages;
            let b = ui.icon_btn_sm(key, ic, name, Look::enabled(works));
            if works { b.on_press(move |st: &mut AppState| change(st, Edit::End, |d| d.page = to)) } else { b }
        };
        let note = self.notes.first().map(|n| measure::fit(n, VIEW[0] - 170.0, 11.0, 450.0)).unwrap_or_default();
        row()
            .w(VIEW[0])
            .h(28.0)
            .items_center()
            .justify_between()
            .child(
                row()
                    .gap(4.0)
                    .items_center()
                    .child(turn("print-page-back", &icons::CHEVRON_LEFT, "Page before", self.page - 1))
                    .child(text(format!("Page {} of {}", self.page, self.pages)).font(TY).color(t.text2))
                    .child(turn("print-page-next", &icons::CHEVRON_RIGHT, "Next page", self.page + 1)),
            )
            .child(ui.hint(note))
    }

    /// The control for one parameter of the engine.
    fn control(&self, ui: &Ui, p: &'static ParamSpec) -> Option<El> {
        let key = p.key;
        let name = p.label;
        let set = move |st: &mut AppState, phase: Edit, v: Value| {
            change(st, phase, |d| {
                d.values.insert(key.into(), v);
            })
        };
        let unit = match p.unit {
            ParamUnit::Percent => "%",
            ParamUnit::Degrees => "°",
            ParamUnit::Pixels => "px",
            ParamUnit::None if LENGTHS.contains(&key) => match self.values.get("units").and_then(Value::as_str) {
                Some("mm") => "mm",
                Some("cm") => "cm",
                Some("pt") => "pt",
                _ => "in",
            },
            ParamUnit::None => "",
        };
        Some(match p.kind {
            ParamKind::Bool { default } => {
                let on = self.values.get(key).and_then(Value::as_bool).unwrap_or(default);
                ui.switch_row(format!("print-{key}"), name, on, move |st: &mut AppState, on| set(st, Edit::End, json!(on)))
            }
            ParamKind::Int { min, max, default } => {
                let v = self.values.get(key).and_then(Value::as_f64).unwrap_or(default as f64);
                let n = Num::new(v as f32, min as f32, max as f32, unit);
                ui.prop_row(
                    name,
                    ui.num_field(&format!("print-{key}"), "", n, 96.0, move |st: &mut AppState, v, phase| set(st, phase, json!(v.round() as i64))),
                )
            }
            ParamKind::Float { min, max, default } => {
                let v = self.values.get(key).and_then(Value::as_f64).unwrap_or(default as f64);
                let (step, places) = if unit == "in" || unit == "cm" { (0.05, 2) } else { (1.0, 1) };
                let n = Num::new(v as f32, min, max, unit).step(step, places);
                ui.prop_row(name, ui.num_field(&format!("print-{key}"), "", n, 96.0, move |st: &mut AppState, v, phase| set(st, phase, json!(v))))
            }
            ParamKind::Choice { options, default } => {
                let current = options.iter().position(|o| self.is(key, o)).unwrap_or(default);
                let names: Vec<String> = options.iter().map(|o| if key == "units" { o.to_string() } else { spoken(o) }).collect();
                let list = ui.select_inline(&format!("print-{key}"), &names, Some(current), SIDE, move |st: &mut AppState, i| {
                    if key == "units" {
                        change(st, Edit::End, |d| d.set_unit(options[i]));
                    } else {
                        set(st, Edit::End, json!(options[i]));
                    }
                });
                col().w(SIDE).gap(2.0).child(row().h(22.0).items_center().child(ui.label2(name))).child(list)
            }
            _ => return None,
        })
    }

    /// Who changes the colors for the printer, and how.
    fn color_settings(&self, ui: &Ui, c: El) -> El {
        let c = c.child(ui.gap(6.0)).child(ui.section("Color management"));
        if self.kind == 2 {
            return c.child(off(ui, "Profile", "Plates use the press profile"));
        }
        if !commands::exists(CONVERT) {
            return c.child(off(ui, "Profile", "Not in this version"));
        }
        let who = ["The printer manages colors", "The application manages colors"].map(String::from);
        let c = c.child(ui.select_inline("print-color", &who, Some(self.managed as usize), SIDE, |st: &mut AppState, i| {
            change(st, Edit::End, |d| (d.managed, d.converted) = (i == 1, None));
        }));
        if !self.managed {
            let reason = if self.target == 0 { "The file keeps its own" } else { "The printer selects it" };
            return c.child(off(ui, "Profile", reason)).child(off(ui, "Rendering intent", reason)).child(off(ui, "Black point compensation", reason));
        }
        let mut c = c;
        for (key, name) in [(PROFILE, "Printer profile"), (INTENT, "Rendering intent")] {
            let Some(ParamKind::Choice { options, .. }) = spec(CONVERT, key).map(|p| p.kind) else { continue };
            let list: Vec<&'static str> = options.iter().copied().filter(|o| *o != "File").collect();
            let now = list.iter().position(|o| self.color.get(key).and_then(Value::as_str) == Some(*o));
            let names: Vec<String> = list.iter().map(|o| o.to_string()).collect();
            c = c.child(col().w(SIDE).gap(2.0).child(row().h(22.0).items_center().child(ui.label2(name))).child(ui.select_inline(
                &format!("print-{key}"),
                &names,
                now,
                SIDE,
                move |st: &mut AppState, i| change_color(st, key, json!(list[i])),
            )));
        }
        let absolute = self.color.get(INTENT).and_then(Value::as_str).is_some_and(|i| i.to_ascii_lowercase().contains("absolute"));
        if absolute {
            return c.child(off(ui, "Black point compensation", "Not for this intent"));
        }
        let on = self.color.get(BLACK) == Some(&json!(true));
        c.child(ui.switch_row("print-black-point", "Black point compensation", on, |st: &mut AppState, on| change_color(st, BLACK, json!(on))))
    }

    fn settings(&self, ui: &Ui) -> El {
        let mut targets = vec!["PDF file".to_string()];
        targets.extend(self.printers.iter().cloned());
        let kinds: Vec<usize> = (0..KINDS.len()).filter(|i| *i == 0 || commands::exists(KINDS[*i].1)).collect();
        let names: Vec<&str> = kinds.iter().map(|i| KINDS[*i].0).collect();
        let now = kinds.iter().position(|i| *i == self.kind).unwrap_or(0);
        let mut c = col().w(SIDE).gap(4.0);
        if names.len() > 1 {
            c = c.child(ui.segmented("print-kind", &names, now, SIDE, move |st: &mut AppState, i| {
                let (kind, unit) = (kinds[i], st.settings.unit.short());
                change(st, Edit::End, |d| {
                    (d.kind, d.page) = (kind, 1);
                    // Separations are files, not pages for a printer.
                    if kind == 2 {
                        d.target = 0;
                    }
                    d.load(unit);
                });
            }));
        }
        c = c.child(ui.section("Print to")).child(ui.select_inline("print-target", &targets, Some(self.target), SIDE, |st: &mut AppState, i| {
            change(st, Edit::End, |d| d.target = if d.kind == 2 { 0 } else { i });
        }));
        if self.target == 0 {
            c = c
                .child(ui.gap(2.0))
                .child(text_field(ui, "print-name", &self.name, "File name", SIDE, |st| edit_of(st, |d: &mut Print| &mut d.name)))
                .child(folder_field(ui, "print-folder", &self.folder, "Folder", SIDE, |d: &mut Print| &mut d.folder));
            c = c.child(off(ui, "Copies, two sides", if self.printers.is_empty() { "No printer found" } else { "Only for a printer" }));
        } else {
            let n = Num::new(self.copies as f32, 1.0, 999.0, "");
            c = c.child(ui.prop_row(
                "Copies",
                ui.num_field("print-copies", "", n, 96.0, |st: &mut AppState, v, phase| {
                    change(st, phase, |d| d.copies = v.round().clamp(1.0, 999.0) as u32)
                }),
            ));
        }
        c = self.color_settings(ui, c);
        for (name, keys) in GROUPS {
            let controls: Vec<El> =
                keys.iter().filter(|k| self.used(k)).filter_map(|k| spec(self.id(), k)).filter_map(|p| self.control(ui, p)).collect();
            if controls.is_empty() {
                continue;
            }
            c = c.child(ui.gap(6.0)).child(ui.section(name));
            for e in controls {
                c = c.child(e);
            }
        }
        c.child(ui.gap(12.0))
    }
}

impl Dialog for Print {
    fn title(&self, _st: &AppState) -> String {
        "Print".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: H }
    }

    fn view(&self, ui: &Ui) -> El {
        el().size(W, H)
            .child(self.preview(ui).absolute(0.0, 0.0))
            .child(self.facts(ui).absolute(0.0, H - 32.0))
            .child(col().key("print-settings").absolute(W - SIDE - 12.0, 0.0).size(SIDE + 12.0, H).scroll(scroll()).child(self.settings(ui)))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let t = ui.t;
        if let Some(p) = &self.asked {
            let note = format!("{} exists already. Replace it?", measure::fit_middle(&file_name(p), 300.0, 12.0, 500.0));
            return Some(
                row()
                    .key("print-replace")
                    .gap(8.0)
                    .items_center()
                    .child(ui.icon(&icons::WARNING, 14.0, t.danger))
                    .child(text(note).font(TY_MED).color(t.text)),
            );
        }
        match self.file() {
            Err(e) if self.target == 0 => Some(text(measure::fit(&e, W - 220.0, 12.0, 450.0)).font(TY).color(t.danger)),
            _ => None,
        }
    }

    fn confirm_label(&self) -> &str {
        match (&self.asked, self.target) {
            (Some(_), _) => "Replace",
            (None, 0) => "Save PDF",
            _ => "Print",
        }
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        self.target > 0 || self.file().is_ok()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let mut p = self.params();
        let printer = self.target.checked_sub(1).and_then(|i| self.printers.get(i)).cloned();
        let done = match &printer {
            Some(name) => {
                p.insert("destination".into(), json!("printer"));
                p.insert("printer".into(), json!(name));
                p.insert("copies".into(), json!(self.copies));
                format!("Sent to {name}")
            }
            None => {
                let file = match self.file() {
                    Ok(f) => f,
                    Err(e) => {
                        st.error(e);
                        return false;
                    }
                };
                if crate::platform::exists(&file) && self.asked.as_ref() != Some(&file) {
                    self.asked = Some(file);
                    return false;
                }
                if spec(self.id(), "destination").is_some() {
                    p.insert("destination".into(), json!("pdf"));
                }
                p.insert("path".into(), json!(file.display().to_string()));
                format!("Saved {}", file_name(&file))
            }
        };
        // Printing does not change the document, so it makes no undo step.
        let result = self.output(st.session()).and_then(|mut copy| {
            let r = copy.as_mut().unwrap_or(st.session_mut()).dispatch(self.id(), &Value::Object(p));
            self.converted = copy;
            r
        });
        match result {
            Ok(_) => {
                st.info(done);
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
    fn at(st: &mut AppState, f: fn(&mut Print)) {
        st.settings.folder = Some(super::path::sample_folder("scene").display().to_string());
        open(st);
        change(st, Edit::End, f);
    }
    vec![
        ("print", |st| at(st, |_| {})),
        ("print-marks", |st| {
            at(st, |d| {
                for k in ["cornerCropMarks", "registrationMarks", "colorBars"] {
                    if d.values.contains_key(k) {
                        d.values.insert(k.into(), json!(true));
                    }
                }
            })
        }),
        ("print-tiles", |st| {
            at(st, |d| {
                if commands::exists(KINDS[1].1) {
                    d.kind = 1;
                    d.load("in");
                }
            })
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> (AppState, PathBuf) {
        let dir = super::super::path::sample_folder(name);
        let _ = std::fs::remove_file(dir.join("Page.pdf"));
        let mut st = AppState::new(true);
        let mut s = StudioSession::new_blank("Page", 60, 40, Rgba8::white());
        s.dirty = false;
        st.add_doc(s);
        st.settings.folder = Some(dir.display().to_string());
        open(&mut st);
        (st, dir)
    }

    #[test]
    fn print_writes_a_pdf_and_changes_no_document() {
        let (mut st, dir) = state("print-pdf");
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert!(std::fs::read(dir.join("Page.pdf")).unwrap().starts_with(b"%PDF"));
        let s = st.session();
        assert_eq!((s.dirty, s.past.len(), s.path.is_none()), (false, 0, true));
    }

    #[test]
    fn an_existing_file_needs_a_second_answer_and_cancel_writes_nothing() {
        let (mut st, dir) = state("print-replace");
        let file = dir.join("Page.pdf");
        std::fs::write(&file, b"old").unwrap();
        st.confirm_dialog();
        assert_eq!(st.dialog.as_ref().unwrap().confirm_label(), "Replace");
        st.cancel_dialog();
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
    }

    #[test]
    fn a_change_of_the_unit_keeps_the_lengths() {
        let (mut st, _) = state("print-unit");
        st.with_dialog::<Print>(|d, _| {
            d.values.insert("units".into(), json!("in"));
            d.values.insert("marginTop".into(), json!(0.5));
            d.set_unit("mm");
            assert_eq!(d.values["marginTop"], json!(12.7));
            d.set_unit("in");
            assert_eq!(d.values["marginTop"], json!(0.5));
        });
    }

    #[test]
    fn the_page_has_a_picture_if_the_engine_can_draw_it() {
        let (st, _) = state("print-picture");
        let d = st.dialog_ref::<Print>().unwrap();
        assert_eq!(d.picture.is_ok(), commands::exists(PREVIEW), "{:?}", d.picture.as_ref().err());
    }
}
