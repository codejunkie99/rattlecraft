//! The Batch window: one action for all pictures of a folder, with the results in another folder.
//!
//! This file also has the fields for a group of output files (folder, name, format, conflict). Layer comps and data sets
//! write groups of files too, and use [`WriteFiles`].

use std::path::Path;

use rattlecraft_engine::studio5::automate::expr::{Pattern, Val};
use rattlecraft_engine::studio5::automate::scope::SessionScope;
use rune::{El, TextEdit, Tx, col, el, row};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::panels::actions;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Num, Ui, icons, measure};

const W: f32 = 620.0;
const H: f32 = 460.0;
const SIDE_W: f32 = 296.0;
const LIST_W: f32 = 299.0;
/// A longer list shows only its first files, because each line is an element of the window.
const MAX_ROWS: usize = 200;

/// The name in the engine, the name for a person, and true if the format has a quality.
const FORMATS: [(&str, &str, bool); 7] = [
    ("jpg", "JPEG", true),
    ("png", "PNG", false),
    ("webp", "WebP", false),
    ("tiff", "TIFF", false),
    ("psd", "Photoshop (PSD)", false),
    ("rcraft", "RattleCraft project", false),
    ("ora", "OpenRaster", false),
];
const PNG: usize = 1;
const CONFLICTS: [&str; 3] = ["rename", "overwrite", "skip"];

// ---- Output files ----

/// Where a group of files goes. It is in the state of the Actions panel and not in the window, because a text field needs a
/// place that always exists.
pub struct Files {
    pub source: TextEdit,
    pub folder: TextEdit,
    pub pattern: TextEdit,
    pub format: usize,
    pub quality: u32,
    pub conflict: usize,
}

impl Default for Files {
    fn default() -> Self {
        Self::new("", "{name}", 0)
    }
}

impl Files {
    fn new(folder: &str, pattern: &str, format: usize) -> Self {
        Self { source: TextEdit::new(""), folder: TextEdit::new(folder), pattern: TextEdit::new(pattern), format, quality: 90, conflict: 0 }
    }

    fn format(&self) -> (&'static str, &'static str, bool) {
        FORMATS[self.format.min(FORMATS.len() - 1)]
    }

    /// The parameters that all commands for a group of files share.
    fn params(&self) -> Value {
        let (format, _, has_quality) = self.format();
        let mut v = json!({"pattern": self.pattern.text.trim(), "format": format, "conflict": CONFLICTS[self.conflict.min(2)]});
        if has_quality {
            v["quality"] = json!(self.quality);
        }
        v
    }

    fn is_complete(&self, s: &AppState) -> bool {
        !self.folder.text.trim().is_empty() && example(s, self, "photo").is_ok()
    }
}

/// The name that the pattern gives to the first file. The error text comes from the engine.
fn example(s: &AppState, f: &Files, name: &str) -> Result<String, String> {
    let [w, h] = s.doc_size();
    let (format, ..) = f.format();
    let scope = SessionScope::new(s.session())
        .with("name", Val::text(name))
        .with("set", Val::text(name))
        .with("ext", Val::text("png"))
        .with("index", Val::num(1.0))
        .with("count", Val::num(1.0))
        .with("width", Val::num(w))
        .with("height", Val::num(h))
        .with("date", Val::text(""))
        .with("format", Val::text(format))
        .with("folder", Val::text("Pictures"))
        .with("comment", Val::text(""))
        .with("action", Val::text(""));
    Ok(format!("{}.{format}", Pattern::parse_name(f.pattern.text.trim())?.file_name(&scope)?))
}

fn field(ui: &Ui, name: &str, w: f32, control: El) -> El {
    col().w(w).gap(4.0).child(ui.label2(name.to_string())).child(control)
}

/// A folder as text, and a button that takes the folder of a file. The window of the system can select only files.
fn folder_field(ui: &Ui, key: &'static str, name: &str, w: f32, now: &TextEdit, get: fn(&mut Files) -> &mut TextEdit) -> El {
    let pick = ui.icon_btn_sm(format!("{key}-pick"), &icons::FOLDER, "Use the folder of a file", Look::Idle).on_press(move |st: &mut AppState, tx: &mut Tx| {
        st.pick_file(move |st, path| {
            if let Some(dir) = path.parent() {
                *get(&mut st.panels.actions.files) = TextEdit::new(dir.display().to_string());
            }
        });
        st.flush(tx);
    });
    let input = ui.input(key, now, "Path of a folder", w - 28.0, move |st| get(&mut st.panels.actions.files));
    field(ui, name, w, row().w(w).gap(4.0).items_center().child(input).child(pick))
}

/// Folder, file name with an example, format, and what happens when a file exists.
fn output_fields(ui: &Ui, w: f32, sample: &str) -> El {
    let f = &ui.s.panels.actions.files;
    let name = match example(ui.s, f, sample) {
        Ok(n) => ui.hint(measure::fit_middle(&format!("Example: {n}"), w, 11.0, 450.0)),
        Err(e) => ui.text(measure::fit(&e, w, 11.0, 450.0), TY_SMALL, ui.t.danger),
    };
    let pattern = ui.input("files-pattern", &f.pattern, "{name}", w, |st| &mut st.panels.actions.files.pattern);
    let formats: Vec<String> = FORMATS.iter().map(|x| x.1.to_string()).collect();
    let quality_w = Ui::num_field_w("Quality", "100 %");
    let has_quality = f.format().2;
    let format_w = if has_quality { w - quality_w - 8.0 } else { w };
    let mut format = row().w(w).gap(8.0).child(ui.select_inline("files-format", &formats, Some(f.format), format_w, |st, i| st.panels.actions.files.format = i));
    if has_quality {
        let n = Num::new(f.quality as f32, 1.0, 100.0, "%");
        format = format.child(ui.num_field("files-quality", "Quality", n, quality_w, |st, v, phase| {
            if phase != Edit::Begin {
                st.panels.actions.files.quality = v.round() as u32;
            }
        }));
    }
    col()
        .w(w)
        .gap(12.0)
        .child(folder_field(ui, "files-folder", "Target folder", w, &f.folder, |f| &mut f.folder))
        .child(field(ui, "File name", w, col().w(w).gap(4.0).child(pattern).child(name)))
        .child(field(ui, "Format", w, format))
        .child(field(
            ui,
            "If a file exists",
            w,
            ui.segmented("files-conflict", &["New name", "Replace", "Skip"], f.conflict, w, |st, i| st.panels.actions.files.conflict = i),
        ))
}

fn problem_line(ui: &Ui, text: &str, w: f32) -> El {
    row().key("files-problem").role("alert").w(w).gap(6.0).child(ui.icon(&icons::WARNING, 14.0, ui.t.danger)).child(ui.paragraph(text, w - 20.0))
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

// ---- Batch ----

/// The result of one file, or its plan before the batch runs.
#[derive(Clone, Debug, PartialEq)]
struct FileLine {
    file: String,
    detail: String,
    failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Report {
    lines: Vec<FileLine>,
    total: usize,
    failed: usize,
    /// The engine only made the list of names. No file was written.
    plan: bool,
}

impl Report {
    /// Reads the answer of `file.automate.batch`.
    fn read(v: &Value) -> Self {
        let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
        let files = v["files"].as_array().map(Vec::as_slice).unwrap_or_default();
        let plan = v["dryRun"].as_bool().unwrap_or(false);
        let line = |f: &Value| {
            let file = file_name(&text(f, "file"));
            if let Some(e) = f["error"].as_str() {
                return FileLine { file, detail: e.to_string(), failed: true };
            }
            if f["cancelled"].as_bool() == Some(true) {
                return FileLine { file, detail: "Not started, because an earlier file had an error".into(), failed: false };
            }
            let outputs = f["outputs"].as_array().map(Vec::as_slice).unwrap_or_default();
            let mut detail = outputs
                .iter()
                .map(|o| {
                    let name = file_name(&text(o, "path"));
                    if o["exists"].as_bool() == Some(true) { format!("{name} exists and stays as it is") } else { name }
                })
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(n) = f["skippedSteps"].as_u64() {
                detail.push_str(&format!(", {n} steps did not run"));
            }
            FileLine { file, detail, failed: false }
        };
        Self { lines: files.iter().map(line).collect(), total: files.len(), failed: files.iter().filter(|f| f["error"].is_string()).count(), plan }
    }

    fn summary(&self) -> String {
        let files = if self.total == 1 { "1 file".to_string() } else { format!("{} files", self.total) };
        match (self.plan, self.failed) {
            (true, 0) => format!("{files}, nothing is written yet"),
            (false, 0) => format!("{files} done"),
            (_, n) => format!("{files}, {n} with an error"),
        }
    }
}

pub struct Batch {
    /// Position in the list of all actions. None changes only the format.
    action: Option<usize>,
    subfolders: bool,
    stop: bool,
    report: Option<Report>,
    problem: Option<String>,
}

/// Opens the window with the active action.
pub fn open(st: &mut AppState) {
    let folder = st.session().io.default_output("batch").display().to_string();
    st.panels.actions.files = Files::new(&folder, "{name}", 0);
    let action = actions::active_index(st);
    st.open_dialog(Batch { action, subfolders: false, stop: false, report: None, problem: None });
}

impl Batch {
    fn params(&self, st: &AppState, plan: bool) -> Value {
        let f = &st.panels.actions.files;
        let mut v = f.params();
        v["input"] = json!(f.source.text.trim());
        v["output"] = json!(f.folder.text.trim());
        v["subfolders"] = json!(self.subfolders);
        v["keepFolders"] = json!(self.subfolders);
        v["onError"] = json!(if self.stop { "stop" } else { "continue" });
        v["dryRun"] = json!(plan);
        let names = actions::names(st);
        if let Some((set, action)) = self.action.and_then(|i| names.get(i)) {
            v["set"] = json!(set);
            v["action"] = json!(action);
        }
        v
    }

    fn run(&mut self, st: &mut AppState, plan: bool) {
        let params = self.params(st, plan);
        (self.report, self.problem) = match st.session_mut().dispatch("file.automate.batch", &params) {
            Ok(v) => (Some(Report::read(&v)), None),
            Err(e) => (None, Some(e)),
        };
        if self.report.as_ref().is_some_and(|r| r.total == 0) {
            self.problem = Some("The source folder has no picture. Select another folder.".into());
            self.report = None;
        }
    }

    fn is_done(&self) -> bool {
        self.report.as_ref().is_some_and(|r| !r.plan)
    }

    fn settings(&self, ui: &Ui) -> El {
        let mut options = vec!["No action, only the format".to_string()];
        options.extend(actions::names(ui.s).into_iter().map(|(set, action)| format!("{action} ({set})")));
        let now = self.action.map_or(0, |i| i + 1).min(options.len() - 1);
        let action = ui.select_inline("batch-action", &options, Some(now), SIDE_W, |st, i| {
            st.with_dialog::<Batch>(|d, _| {
                d.action = i.checked_sub(1);
                d.report = None;
            });
        });
        let f = &ui.s.panels.actions.files;
        let source = folder_field(ui, "batch-source", "Source folder", SIDE_W, &f.source, |f| &mut f.source);
        let deep = ui.switch_row("batch-subfolders", "Include subfolders", self.subfolders, |st, on| {
            st.with_dialog::<Batch>(|d, _| {
                d.subfolders = on;
                d.report = None;
            });
        });
        let stop = ui.segmented("batch-error", &["Go on", "Stop"], self.stop as usize, SIDE_W, |st, i| st.with_dialog::<Batch>(|d, _| d.stop = i == 1));
        col()
            .w(SIDE_W)
            .gap(12.0)
            .child(field(ui, "Action", SIDE_W, action))
            .child(col().w(SIDE_W).gap(4.0).child(source).child(deep))
            .child(output_fields(ui, SIDE_W, "photo"))
            .child(field(ui, "After an error", SIDE_W, stop))
    }

    fn results(&self, ui: &Ui) -> El {
        let t = ui.t;
        let check = |kind| ui.btn("batch-check", "Check files", kind).on_press(|st: &mut AppState| st.with_dialog::<Batch>(|d, st| d.run(st, true)));
        let mut out = col().w(LIST_W).gap(8.0);
        if let Some(e) = &self.problem {
            out = out.child(problem_line(ui, e, LIST_W));
        }
        let Some(r) = &self.report else {
            return out.child(ui.empty("No files yet", "A check lists the files and their new names. It writes nothing.", Some(check(Button::Secondary))));
        };
        let head = row().w(LIST_W).h(size::BUTTON_H).items_center().justify_between().child(ui.label(measure::fit(&r.summary(), LIST_W - 100.0, 12.0, 450.0)));
        out = out.child(head.child(check(Button::Quiet)));
        for (i, l) in r.lines.iter().take(MAX_ROWS).enumerate() {
            let sign = match (l.failed, r.plan) {
                (true, _) => ui.icon(&icons::WARNING, 14.0, t.danger),
                (false, true) => el().size(14.0, 14.0),
                (false, false) => ui.icon(&icons::CHECK, 14.0, t.ok),
            };
            let detail = if l.failed { ui.paragraph(&l.detail, LIST_W - 22.0) } else { ui.hint(measure::fit_middle(&l.detail, LIST_W - 22.0, 11.0, 450.0)) };
            out = out.child(
                row()
                    .key(format!("batch-file-{i}"))
                    .role("listitem")
                    .w(LIST_W)
                    .gap(8.0)
                    .child(sign)
                    .child(col().w(LIST_W - 22.0).gap(2.0).child(ui.label(measure::fit_middle(&l.file, LIST_W - 22.0, 12.0, 450.0))).child(detail)),
            );
        }
        if r.lines.len() > MAX_ROWS {
            out = out.child(ui.hint(format!("{} more files", r.lines.len() - MAX_ROWS)));
        }
        out
    }
}

impl Dialog for Batch {
    fn title(&self, _st: &AppState) -> String {
        "Batch".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: H }
    }

    fn confirm_label(&self) -> &str {
        if self.is_done() { "Done" } else { "Run" }
    }

    fn can_confirm(&self, st: &AppState) -> bool {
        let f = &st.panels.actions.files;
        self.is_done() || (!f.source.text.trim().is_empty() && f.is_complete(st))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let again = || ui.btn("batch-again", "Run again", Button::Quiet).on_press(|st: &mut AppState| st.with_dialog::<Batch>(|d, st| d.run(st, false)));
        self.is_done().then(again)
    }

    fn view(&self, ui: &Ui) -> El {
        let line = el().w(1.0).h(H).fill(ui.t.line);
        row().w(W).gap(12.0).child(self.settings(ui)).child(line).child(self.results(ui))
    }

    /// The first press runs the batch and keeps the window open for the list of results. The second press closes it.
    fn confirm(&mut self, st: &mut AppState) -> bool {
        if self.is_done() {
            return true;
        }
        self.run(st, false);
        false
    }
}

// ---- One file for each comp or data set ----

/// A window for the commands that write one file for each layer comp or data set.
pub struct WriteFiles {
    title: &'static str,
    command: &'static str,
    /// The name of the first comp or data set, for the example.
    sample: String,
    problem: Option<String>,
}

impl WriteFiles {
    pub fn open(st: &mut AppState, title: &'static str, command: &'static str, folder: &str, sample: String) {
        let folder = st.session().io.default_output(folder).display().to_string();
        st.panels.actions.files = Files::new(&folder, "{index:02}_{name}", PNG);
        st.open_dialog(Self { title, command, sample, problem: None });
    }
}

impl Dialog for WriteFiles {
    fn title(&self, _st: &AppState) -> String {
        self.title.into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: 320.0, h: 268.0 }
    }

    fn confirm_label(&self) -> &str {
        "Export"
    }

    fn can_confirm(&self, st: &AppState) -> bool {
        st.panels.actions.files.is_complete(st)
    }

    fn view(&self, ui: &Ui) -> El {
        let mut out = col().w(320.0).gap(12.0);
        if let Some(e) = &self.problem {
            out = out.child(problem_line(ui, e, 320.0));
        }
        out.child(output_fields(ui, 320.0, &self.sample))
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let f = &st.panels.actions.files;
        let mut params = f.params();
        params["dir"] = json!(f.folder.text.trim());
        let result = st.session_mut().dispatch(self.command, &params);
        st.touch();
        match result {
            Ok(v) => {
                st.info(format!("Wrote {} files to {}", v["count"].as_u64().unwrap_or(0), v["dir"].as_str().unwrap_or_default()));
                true
            }
            Err(e) => {
                self.problem = Some(e);
                false
            }
        }
    }
}

// ---- Scenes ----

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("batch", scene_settings), ("batch-results", scene_results)]
}

fn scene_settings(st: &mut AppState) {
    actions::scene_recorded(st);
    open(st);
    let f = &mut st.panels.actions.files;
    f.source = TextEdit::new("/home/person/Pictures/Coast");
    f.pattern = TextEdit::new("{name}_{index:03}");
}

fn scene_results(st: &mut AppState) {
    scene_settings(st);
    let line = |file: &str, detail: &str, failed| FileLine { file: file.into(), detail: detail.into(), failed };
    let lines = vec![
        line("coast at dusk.png", "coast at dusk_001.jpg", false),
        line("harbor.tif", "harbor_002.jpg", false),
        line("old scan.psd", "The file is not complete. Open it in the program that made it and save it again.", true),
        line("pier.jpg", "pier_004.jpg", false),
    ];
    st.with_dialog::<Batch>(|d, _| d.report = Some(Report { total: lines.len(), failed: 1, lines, plan: false }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_follows_the_pattern_and_reports_a_wrong_one() {
        let mut st = AppState::new(true);
        open(&mut st);
        st.panels.actions.files.pattern = TextEdit::new("{name}_{index:03}");
        assert_eq!(example(&st, &st.panels.actions.files, "photo").as_deref(), Ok("photo_001.jpg"));
        st.panels.actions.files.pattern = TextEdit::new("{name");
        assert!(example(&st, &st.panels.actions.files, "photo").is_err());
        assert!(!st.dialog_ref::<Batch>().is_some_and(|d| d.can_confirm(&st)));
    }

    #[test]
    fn a_wrong_folder_keeps_the_window_open_and_the_document_unchanged() {
        let mut st = AppState::new(true);
        let steps = st.session().past.len();
        open(&mut st);
        st.panels.actions.files.source = TextEdit::new("no such folder");
        st.confirm_dialog();
        let d = st.dialog_ref::<Batch>().expect("the window stays open");
        assert!(d.problem.is_some() && d.report.is_none());
        st.cancel_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn the_report_names_errors_outputs_and_files_that_did_not_start() {
        let v = json!({"dryRun": false, "files": [
            {"file": "in/a.png", "ok": true, "outputs": [{"path": "out/a.jpg", "written": true}], "skippedSteps": 2},
            {"file": "in/b.png", "ok": false, "outputs": [], "error": "Step 1 has a wrong value"},
            {"file": "in/c.png", "ok": false, "outputs": [], "cancelled": true},
        ]});
        let r = Report::read(&v);
        assert_eq!((r.total, r.failed, r.plan), (3, 1, false));
        assert_eq!(r.lines[0].detail, "a.jpg, 2 steps did not run");
        assert!(r.lines[1].failed && r.lines[1].detail.contains("Step 1"));
        assert!(r.lines[2].detail.starts_with("Not started"));
        assert_eq!(r.summary(), "3 files, 1 with an error");
        assert_eq!(Report::read(&json!({})).total, 0);
    }
}
