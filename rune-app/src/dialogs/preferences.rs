//! The settings of the application.
//!
//! [`Settings`] holds the values that have no other place in the state. `prefs.rs` writes them to the settings file. The
//! window changes everything at once, so it has no OK button. Each control works on the running application.

use std::path::Path;

use rattlecraft_engine::session::StudioSession;
use rune::{El, SurfaceFit, TextEdit, col, el, row, text};
use serde_json::{Value, json};

use super::path::{FOOT, HEAD, folder_field, folder_of, select_list, window};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::display;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Num, Ui, icons, measure};

// ---- Units ----

/// A unit of length for sizes on paper and on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Px,
    In,
    Cm,
    Mm,
    Pt,
}

impl Unit {
    pub const ALL: [Unit; 5] = [Unit::Px, Unit::In, Unit::Cm, Unit::Mm, Unit::Pt];

    pub fn name(self) -> &'static str {
        match self {
            Unit::Px => "Pixels",
            Unit::In => "Inches",
            Unit::Cm => "Centimeters",
            Unit::Mm => "Millimeters",
            Unit::Pt => "Points",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Unit::Px => "px",
            Unit::In => "in",
            Unit::Cm => "cm",
            Unit::Mm => "mm",
            Unit::Pt => "pt",
        }
    }

    pub fn decimals(self) -> u8 {
        match self {
            Unit::Px => 0,
            Unit::In => 3,
            Unit::Cm => 2,
            Unit::Mm | Unit::Pt => 1,
        }
    }

    /// The number of pixels in one unit at `ppi` pixels per inch.
    pub fn pixels(self, ppi: f64) -> f64 {
        match self {
            Unit::Px => 1.0,
            Unit::In => ppi,
            Unit::Cm => ppi / 2.54,
            Unit::Mm => ppi / 25.4,
            Unit::Pt => ppi / 72.0,
        }
    }

    pub fn from_short(s: &str) -> Option<Unit> {
        Unit::ALL.into_iter().find(|u| u.short() == s)
    }
}

// ---- Settings ----

/// A size that a person used for a new document.
#[derive(Clone, Debug, PartialEq)]
pub struct UsedSize {
    pub w: f64,
    pub h: f64,
    pub unit: Unit,
    pub ppi: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The folder for new files. None means the pictures folder of the user.
    pub folder: Option<String>,
    /// Minutes between two recovery files. Zero switches them off.
    pub autosave: u32,
    pub undo_steps: u32,
    /// The largest memory for the undo steps of one document, in megabytes.
    pub undo_memory: u32,
    /// The unit in the windows for a new document and for printing.
    pub unit: Unit,
    /// The wheel moves the view. Without this, it zooms.
    pub wheel_moves: bool,
    /// Windows, menus and lists open without movement. The setting of the system is also valid while this is false.
    pub reduce_motion: bool,
    /// The profile of the monitor for the colors of the stage.
    pub monitor: display::Choice,
    /// The last commands from the command search, the newest first.
    pub commands: Vec<String>,
    pub sizes: Vec<UsedSize>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            folder: None,
            autosave: 1,
            undo_steps: 50,
            undo_memory: 1024,
            unit: Unit::Px,
            wheel_moves: false,
            reduce_motion: false,
            monitor: display::Choice::Automatic,
            commands: Vec::new(),
            sizes: Vec::new(),
        }
    }
}

/// The command of the engine that sets the limits of the undo history.
const LIMITS: &str = "history.setLimits";

impl Settings {
    pub fn to_json(&self) -> Value {
        json!({
            "folder": self.folder,
            "autosave": self.autosave,
            "undoSteps": self.undo_steps,
            "undoMemory": self.undo_memory,
            "unit": self.unit.short(),
            "wheelMoves": self.wheel_moves,
            "reduceMotion": self.reduce_motion,
            "monitor": self.monitor.text(),
            "commands": self.commands,
            "sizes": self.sizes.iter().map(|s| json!([s.w, s.h, s.unit.short(), s.ppi])).collect::<Vec<_>>(),
        })
    }

    /// Reads the values that are correct. The others keep their value.
    pub fn read(&mut self, v: &Value) {
        let number = |key: &str, max: u64| v[key].as_u64().filter(|n| *n <= max).map(|n| n as u32);
        self.folder = v["folder"].as_str().map(str::to_string).or(self.folder.take());
        self.autosave = number("autosave", 60).unwrap_or(self.autosave);
        self.undo_steps = number("undoSteps", 1000).filter(|n| *n > 0).unwrap_or(self.undo_steps);
        self.undo_memory = number("undoMemory", 65536).filter(|n| *n >= 64).unwrap_or(self.undo_memory);
        self.unit = v["unit"].as_str().and_then(Unit::from_short).unwrap_or(self.unit);
        self.wheel_moves = v["wheelMoves"].as_bool().unwrap_or(self.wheel_moves);
        self.reduce_motion = v["reduceMotion"].as_bool().unwrap_or(self.reduce_motion);
        if let Some(m) = v["monitor"].as_str().and_then(display::Choice::from_text) {
            self.monitor = m;
        }
        if let Some(list) = v["commands"].as_array() {
            self.commands = list.iter().filter_map(Value::as_str).filter(|id| commands::exists(id)).map(str::to_string).take(12).collect();
        }
        if let Some(list) = v["sizes"].as_array() {
            let size = |s: &Value| {
                let side = |i: usize| s[i].as_f64().filter(|n| n.is_finite() && *n > 0.0);
                Some(UsedSize { w: side(0)?, h: side(1)?, unit: Unit::from_short(s[2].as_str()?)?, ppi: side(3)? })
            };
            self.sizes = list.iter().filter_map(size).take(9).collect();
        }
    }

    /// Puts a command at the start of the list of recent commands.
    pub fn note_command(&mut self, id: &str) {
        self.commands.retain(|c| c != id);
        self.commands.insert(0, id.to_string());
        self.commands.truncate(12);
    }

    pub fn note_size(&mut self, s: UsedSize) {
        self.sizes.retain(|o| *o != s);
        self.sizes.insert(0, s);
        self.sizes.truncate(9);
    }

    /// Gives the limits of the undo history to a document.
    pub fn apply_to(&self, s: &mut StudioSession) {
        if commands::exists(LIMITS) {
            let _ = s.dispatch(LIMITS, &json!({"maxSteps": self.undo_steps, "memoryMb": self.undo_memory}));
        }
    }
}

// ---- The window ----

const SECTIONS: [(&str, &rune::Icon); 5] = [
    ("Interface", &icons::PROPERTIES),
    ("Files", &icons::FOLDER),
    ("Performance", &icons::HISTORY),
    ("Units", &icons::RULER),
    ("Tools", &icons::BRUSHES),
];

pub struct Preferences {
    section: usize,
    folder: TextEdit,
}

const W: f32 = 640.0;
const H: f32 = 448.0;
const SIDE: f32 = 168.0;
const BODY: f32 = W - SIDE - 48.0;

pub fn open(st: &mut AppState) {
    let folder = st.settings.folder.clone().unwrap_or_default();
    st.open_dialog(Preferences { section: 0, folder: TextEdit::new(folder) });
}

fn change(st: &mut AppState, f: impl FnOnce(&mut Settings)) {
    f(&mut st.settings);
    crate::prefs::save(st);
}

impl Preferences {
    /// Uses the folder in the text field. An empty text means the usual folder.
    fn use_folder(&self, st: &mut AppState) -> bool {
        let typed = self.folder.text.trim();
        let folder = (!typed.is_empty()).then(|| folder_of(typed));
        if folder.as_ref().is_some_and(|f| !crate::platform::is_dir(f)) {
            st.error("This folder does not exist. The folder for new files stays the same.");
            return false;
        }
        let folder = folder.map(|f| f.display().to_string());
        if folder != st.settings.folder {
            change(st, |s| s.folder = folder);
        }
        true
    }

    /// A small drawing of the window in the colors of a palette.
    fn palette_card(&self, ui: &Ui, p: Palette, w: f32) -> El {
        let (t, c) = (ui.t, p.theme());
        let on = ui.s.palette == p;
        let h = 72.0;
        let bar = |x: f32, y: f32, bw: f32, color| el().absolute(x, y).size(bw, 3.0).radius(1.5).fill(color);
        let mut dock = el().absolute(w - 40.0, 10.0).size(38.0, h - 12.0).fill(c.panel);
        for i in 0..4 {
            dock = dock.child(bar(6.0, 8.0 + i as f32 * 10.0, if i == 0 { 16.0 } else { 26.0 }, if i == 0 { c.text } else { c.text3 }));
        }
        let picture = el().absolute(20.0, 20.0).size(w - 74.0, h - 32.0).child(match ui.s.navigator_image([256, 192]) {
            Some(px) if !ui.s.home => el().w_full().h_full().pixels_fit(&px, SurfaceFit::Fill),
            _ => el().w_full().h_full().fill(c.control),
        });
        let drawing = el()
            .size(w, h)
            .radius(size::R_BUTTON)
            .clip_rounded(size::R_BUTTON)
            .fill(c.stage)
            .border(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.line_strong })
            .child(el().absolute(0.0, 0.0).size(w, 10.0).fill(c.chrome))
            .child(el().absolute(0.0, 10.0).size(10.0, h - 10.0).fill(c.chrome))
            .child(picture)
            .child(dock);
        col()
            .key(format!("pref-palette-{}", p.label()))
            .role("radio")
            .w(w)
            .gap(6.0)
            .hit()
            .on_press(move |st: &mut AppState| {
                st.palette = p;
                crate::prefs::save(st);
            })
            .child(drawing)
            .child(row().w(w).center().child(text(p.label()).font(if on { TY_MED } else { TY }).color(if on { t.text } else { t.text2 })))
    }

    /// A title, a control at the right side and an explanation below.
    fn line(&self, ui: &Ui, name: &str, help: &str, control: El) -> El {
        let mut c = col().w(BODY).child(ui.prop_row(name, control));
        if !help.is_empty() {
            c = c.child(ui.paragraph(help, BODY - 120.0));
        }
        c
    }

    fn interface(&self, ui: &Ui) -> El {
        let mut cards = row().w(BODY).gap(12.0);
        for p in Palette::ALL {
            cards = cards.child(self.palette_card(ui, p, (BODY - 36.0) / 4.0));
        }
        let v = &ui.s.view;
        let switch = |key: &'static str, name: &str, on: bool, set: fn(&mut AppState, bool)| {
            ui.switch_row(key, name, on, move |st: &mut AppState, on| {
                set(st, on);
                crate::prefs::save(st);
            })
        };
        col()
            .w(BODY)
            .gap(4.0)
            .child(ui.section("Brightness"))
            .child(cards)
            .child(ui.gap(12.0))
            .child(ui.section("Show"))
            .child(switch("pref-taskbar", "Task bar with the next useful actions", v.task_bar, |st, on| st.view.task_bar = on))
            .child(switch("pref-rulers", "Rulers", v.rulers, |st, on| st.view.rulers = on))
            .child(switch("pref-pixelgrid", "Lines between pixels from 800 % on", v.pixel_grid, |st, on| st.view.pixel_grid = on))
            .child(switch("pref-motion", "Reduce motion", ui.s.settings.reduce_motion, |st, on| st.settings.reduce_motion = on))
            .child(ui.gap(12.0))
            .child(ui.section("Wheel"))
            .child(switch("pref-wheel", "The wheel moves the view, and zooms with Ctrl, Cmd or Alt", ui.s.settings.wheel_moves, |st, on| {
                st.settings.wheel_moves = on
            }))
            .child(ui.gap(12.0))
            .child(ui.section("Monitor profile"))
            .child(ui.select_inline(
                "pref-monitor",
                &display::Choice::NAMES.map(String::from),
                Some(ui.s.settings.monitor.index()),
                240.0,
                display::choose,
            ))
            .child(ui.hint(display::in_use(&ui.s.settings.monitor)))
    }

    fn files(&self, ui: &Ui) -> El {
        let s = &ui.s.settings;
        let n = Num::new(s.autosave as f32, 0.0, 60.0, "min");
        let field = ui.num_field("pref-autosave", "", n, 72.0, |st: &mut AppState, v, _| change(st, |s| s.autosave = v.round() as u32));
        let help = if s.autosave == 0 {
            "Off. After a crash, changes that you did not save are lost."
        } else {
            "The application writes a recovery file of each changed document. Zero switches this off."
        };
        let recent = ui.s.recent.len();
        let look = Look::enabled(recent > 0);
        let clear = ui.btn_look("pref-clear-recent", "Clear list", Button::Secondary, look);
        let clear = if recent > 0 {
            clear.on_press(|st: &mut AppState| {
                st.recent.clear();
                crate::prefs::save(st);
            })
        } else {
            clear
        };
        col()
            .w(BODY)
            .gap(12.0)
            .child(self.line(ui, "Recovery file every", help, field))
            .child(
                col()
                    .w(BODY)
                    .gap(6.0)
                    .child(row().h(24.0).items_center().child(ui.label2("Folder for new files")))
                    .child(
                        row()
                            .w(BODY)
                            .gap(8.0)
                            .items_center()
                            .child(folder_field(ui, "pref-folder", &self.folder, "Pictures folder", BODY - 64.0, |d: &mut Preferences| &mut d.folder))
                            .child(ui.btn("pref-folder-use", "Use", Button::Secondary).on_press(|st: &mut AppState| {
                                st.with_dialog::<Preferences>(|d, st| {
                                    if d.use_folder(st) {
                                        st.info("The folder for new files is changed.");
                                    }
                                });
                            })),
                    )
                    .child(ui.hint("Save and Export start here if the document has no folder yet.")),
            )
            .child(self.line(ui, &format!("Recent files: {recent}"), "", clear))
    }

    fn performance(&self, ui: &Ui) -> El {
        if !commands::exists(LIMITS) {
            return col().w(BODY).child(ui.empty("Undo history", "This version of the engine has a fixed limit of 32 steps.", None));
        }
        let s = &ui.s.settings;
        let all = |st: &mut AppState| {
            let settings = st.settings.clone();
            for d in &mut st.docs {
                settings.apply_to(&mut d.session);
            }
            st.touch();
        };
        let steps =
            ui.num_field("pref-steps", "", Num::new(s.undo_steps as f32, 1.0, 1000.0, "").step(10.0, 0), 88.0, move |st: &mut AppState, v, phase| {
                st.settings.undo_steps = v.round() as u32;
                // A drag passes many small values. Only the last one can remove steps.
                if phase == crate::ui::Edit::End {
                    change(st, |_| {});
                    all(st);
                }
            });
        let memory = ui.num_field(
            "pref-memory",
            "",
            Num::new(s.undo_memory as f32, 64.0, 65536.0, "MB").step(64.0, 0),
            88.0,
            move |st: &mut AppState, v, phase| {
                st.settings.undo_memory = v.round() as u32;
                if phase == crate::ui::Edit::End {
                    change(st, |_| {});
                    all(st);
                }
            },
        );
        col().w(BODY).gap(12.0).child(self.line(ui, "Undo steps", "The oldest steps go away when a document has more steps than this.", steps)).child(
            self.line(ui, "Memory for undo", "The limit for each document. Large documents can reach this limit before the limit of steps.", memory),
        )
    }

    fn units(&self, ui: &Ui) -> El {
        let field = ui.select_field("pref-unit", ui.s.settings.unit.name(), 148.0);
        col().w(BODY).child(self.line(ui, "Unit for sizes", "The windows for a new document and for printing start with this unit.", field))
    }

    fn tools(&self, ui: &Ui) -> El {
        let t = &ui.s.tools;
        col()
            .w(BODY)
            .gap(4.0)
            .child(ui.section("Move tool"))
            .child(ui.switch_row("pref-autoselect", "Press a layer on the picture to select it", t.move_.auto_select, |st: &mut AppState, on| {
                st.tools.move_.auto_select = on
            }))
            .child(ui.switch_row("pref-frame", "Frame with handles around the layer", t.move_.show_frame, |st: &mut AppState, on| {
                st.tools.move_.show_frame = on
            }))
            .child(ui.switch_row("pref-snap", "Snap to guides, edges and layers", ui.s.view.snap, |st: &mut AppState, on| {
                st.view.snap = on;
                crate::prefs::save(st);
            }))
            .child(ui.gap(12.0))
            .child(ui.section("Brushes with a pen"))
            .child(ui.switch_row("pref-pressure-size", "Pressure changes the size", t.paint.pressure_size, |st: &mut AppState, on| {
                st.tools.paint.pressure_size = on
            }))
            .child(ui.switch_row("pref-pressure-opacity", "Pressure changes the opacity", t.paint.pressure_opacity, |st: &mut AppState, on| {
                st.tools.paint.pressure_opacity = on
            }))
            .child(ui.switch_row("pref-pressure-speed", "A fast mouse has less pressure", t.paint.speed_pressure, |st: &mut AppState, on| {
                st.tools.paint.speed_pressure = on
            }))
    }
}

impl Dialog for Preferences {
    fn title(&self, _st: &AppState) -> String {
        "Preferences".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        // Each control works at once, so the window has no Cancel button.
        Place::Plain { w: W, h: H + HEAD + FOOT }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let mut side = col().absolute(16.0, 0.0).w(SIDE - 16.0).gap(2.0);
        for (i, (name, ic)) in SECTIONS.iter().enumerate() {
            let on = i == self.section;
            let mut line = row()
                .key(format!("pref-section-{i}"))
                .role("tab")
                .w(SIDE - 16.0)
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .radius(size::R_BUTTON)
                .items_center()
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.commit_typing();
                    st.controls.open_select = None;
                    st.with_dialog::<Preferences>(|d, _| d.section = i);
                })
                .child(ui.icon(ic, 14.0, if on { t.text } else { t.text2 }))
                .child(text(measure::fit(name, SIDE - 60.0, 12.0, 450.0)).font(if on { TY_MED } else { TY }).color(if on {
                    t.text
                } else {
                    t.text2
                }));
            if on {
                line = line.fill(t.press);
            }
            side = side.child(line);
        }
        let body = match self.section {
            0 => self.interface(ui),
            1 => self.files(ui),
            2 => self.performance(ui),
            3 => self.units(ui),
            _ => self.tools(ui),
        };
        let mut out = el()
            .size(W, H)
            .child(side)
            .child(el().absolute(SIDE + 8.0, 0.0).size(1.0, H).fill(t.line))
            .child(col().key("pref-body").absolute(SIDE + 24.0, 0.0).size(BODY + 24.0, H).scroll(scroll()).child(body));
        let units: Vec<String> = Unit::ALL.iter().map(|u| u.name().to_string()).collect();
        if self.section == 3
            && let Some(l) = select_list(
                ui,
                "pref-unit",
                &units,
                Unit::ALL.iter().position(|u| *u == ui.s.settings.unit),
                [SIDE + 24.0 + BODY - 148.0, 4.0],
                148.0,
                [W, H],
                |st, i| {
                    change(st, |s| s.unit = Unit::ALL[i]);
                },
            )
        {
            out = out.child(l);
        }
        window(ui, "Preferences", [W, H], out, ui.hint("Changes work at once."))
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        self.use_folder(st)
    }
}

/// A short text for a folder: the home folder becomes `~`.
pub(crate) fn short_folder(p: &Path) -> String {
    match super::path::home().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn at(st: &mut AppState, section: usize) {
        open(st);
        st.with_dialog::<Preferences>(|d, _| d.section = section);
    }
    vec![
        ("preferences", |st| at(st, 0)),
        ("preferences-files", |st| at(st, 1)),
        ("preferences-performance", |st| at(st, 2)),
        ("preferences-units", |st| at(st, 3)),
        ("preferences-tools", |st| at(st, 4)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_wrong_values_are_ignored() {
        let mut a = Settings {
            folder: Some("/tmp".into()),
            autosave: 5,
            undo_steps: 90,
            undo_memory: 256,
            unit: Unit::Mm,
            wheel_moves: true,
            reduce_motion: true,
            ..Settings::default()
        };
        a.note_command("edit.undo");
        a.note_size(UsedSize { w: 210.0, h: 297.0, unit: Unit::Mm, ppi: 300.0 });
        let mut b = Settings::default();
        b.read(&a.to_json());
        assert_eq!(a, b);
        b.read(&json!({"autosave": -4, "undoSteps": 0, "undoMemory": 1, "unit": "mile", "reduceMotion": "no", "sizes": [[0, 1, "px", 72], "x"], "commands": ["no.such", 4]}));
        b.read(&json!({"autosave": -4, "undoSteps": 0, "undoMemory": 1, "unit": "mile", "monitor": 3, "sizes": [[0, 1, "px", 72], "x"], "commands": ["no.such", 4]}));
        assert_eq!((b.autosave, b.undo_steps, b.undo_memory, b.unit), (5, 90, 256, Unit::Mm));
        assert_eq!(b.monitor, a.monitor);
        assert!(b.sizes.is_empty() && b.commands.is_empty());
        assert!(b.reduce_motion, "a text is not a value for a switch");
        b.read(&json!({"reduceMotion": false}));
        assert!(!b.reduce_motion);
        b.read(&Value::Null);
        assert_eq!(b.autosave, 5);
    }

    #[test]
    fn recent_lists_have_no_doubles_and_a_limit() {
        let mut s = Settings::default();
        for i in 0..40 {
            s.note_command(["edit.undo", "edit.redo", "select.all"][i % 3]);
        }
        assert_eq!(s.commands, ["edit.undo", "select.all", "edit.redo"]);
    }

    #[test]
    fn a_folder_that_does_not_exist_is_not_used() {
        let mut st = AppState::new(true);
        open(&mut st);
        st.with_dialog::<Preferences>(|d, _| d.folder.text = "/no/such/folder".into());
        st.confirm_dialog();
        assert!(st.dialog.is_some() && st.settings.folder.is_none());
        let dir = std::env::temp_dir().display().to_string();
        let typed = dir.clone();
        st.with_dialog::<Preferences>(move |d, _| d.folder.text = typed);
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.settings.folder, Some(dir));
    }

    #[test]
    fn units_have_the_sizes_of_the_standard() {
        for u in Unit::ALL {
            assert_eq!(Unit::from_short(u.short()), Some(u));
        }
        assert_eq!(Unit::In.pixels(300.0), 300.0);
        assert!((Unit::Mm.pixels(300.0) * 25.4 - 300.0).abs() < 1e-9);
        assert!((Unit::Cm.pixels(72.0) * 2.54 - 72.0).abs() < 1e-9);
        assert!((Unit::Pt.pixels(144.0) - 2.0).abs() < 1e-9);
    }
}
