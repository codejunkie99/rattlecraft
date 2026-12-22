//! The Batch window: one action for all pictures of a folder, with the results in another folder.
//!
//! The batch runs in its own thread (see [`crate::jobs`]). The window shows the file that runs now and the progress. The
//! person can hide the window. Then the status bar shows the progress, and the menu command opens the window again.
//!
//! This file also has the fields for a group of output files (folder, name, format, conflict). Layer comps and data sets
//! write groups of files too, and use [`WriteFiles`].

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rattlecraft_engine::studio5::automate::batch;
use rattlecraft_engine::studio5::automate::expr::{Pattern, Val};
use rattlecraft_engine::studio5::automate::scope::SessionScope;
use rattlecraft_engine::studio5::params::Params;
use rune::{El, TextEdit, Tx, col, el, row};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::jobs;
use crate::panels::actions;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Num, Ui, icons, measure};

const W: f32 = 620.0;
const H: f32 = 460.0;
const SIDE_W: f32 = 296.0;
const LIST_W: f32 = 299.0;
/// A longer list shows only its first files, because each line is an element of the window.
const MAX_ROWS: usize = 200;
/// The time between two looks at the counters of the engine.
const LOOK: Duration = Duration::from_millis(20);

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
    let pick = ui.icon_btn_sm(format!("{key}-pick"), &icons::FOLDER, "Use the folder of a file", Look::Idle).on_press(
        move |st: &mut AppState, tx: &mut Tx| {
            st.pick_file(move |st, path| {
                if let Some(dir) = path.parent() {
                    *get(&mut st.panels.actions.files) = TextEdit::new(dir.display().to_string());
                }
            });
            st.flush(tx);
        },
    );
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
    let mut format =
        row().w(w).gap(8.0).child(ui.select_inline("files-format", &formats, Some(f.format), format_w, |st, i| st.panels.actions.files.format = i));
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
    /// Files that did not start, after an error or after Cancel.
    not_run: usize,
    /// The engine only made the list of names. No file was written.
    plan: bool,
}

impl Report {
    /// Reads the answer of `file.automate.batch`.
    fn read(v: &Value) -> Self {
        let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
        let files = v["files"].as_array().map(Vec::as_slice).unwrap_or_default();
        let plan = v["dryRun"].as_bool().unwrap_or(false);
        let not_started = if v["cancelled"].as_bool() == Some(true) {
            "Not started, because you cancelled the batch"
        } else {
            "Not started, because an earlier file had an error"
        };
        let is_open = |f: &&Value| f["cancelled"].as_bool() == Some(true);
        let line = |f: &Value| {
            let file = file_name(&text(f, "file"));
            if let Some(e) = f["error"].as_str() {
                return FileLine { file, detail: e.to_string(), failed: true };
            }
            if is_open(&f) {
                return FileLine { file, detail: not_started.into(), failed: false };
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
        Self {
            lines: files.iter().map(line).collect(),
            total: files.len(),
            failed: files.iter().filter(|f| f["error"].is_string()).count(),
            not_run: files.iter().filter(is_open).count(),
            plan,
        }
    }

    fn summary(&self) -> String {
        let files = match (self.total, self.not_run) {
            (1, 0) => "1 file".to_string(),
            (n, 0) => format!("{n} files"),
            (n, open) => format!("{} of {n} files", n - open),
        };
        match (self.plan, self.failed) {
            (true, 0) => format!("{files}, nothing is written yet"),
            (false, 0) => format!("{files} done"),
            (_, n) => format!("{files}, {n} with an error"),
        }
    }
}

/// A batch in its own thread. The window reads the counters, and the end of the work writes the result.
pub struct Run {
    progress: Arc<batch::Progress>,
    /// The files in the order in which they start.
    files: Vec<String>,
    /// The engine only makes the list of names.
    plan: bool,
    result: RefCell<Option<Result<Rc<Report>, String>>>,
}

impl Run {
    fn is_running(&self) -> bool {
        self.result.borrow().is_none()
    }

    /// The file that runs now. The engine completes the files in the order of the list, so this is the first file that is
    /// not complete.
    fn current(&self) -> Option<&str> {
        self.files.get(self.progress.counts().0).map(String::as_str)
    }
}

/// Starts a batch beside the window. Without a window (tests and scenes) it is complete after this call.
fn start(st: &mut AppState, params: &Value, plan: bool) -> Result<Rc<Run>, String> {
    let given = Params(params);
    // The job has its own copy of the action and of the file limits. Later changes in the window do not reach it.
    let job = batch::plan(st.session(), &given)?;
    let files: Vec<String> = batch::image_list(st.session(), &given)?.iter().map(|f| f.display().to_string()).collect();
    if files.is_empty() {
        return Err("The source folder has no picture. Select another folder.".into());
    }
    let progress = Arc::new(batch::Progress::default());
    let run = Rc::new(Run { progress: progress.clone(), files, plan, result: RefCell::new(None) });
    st.panels.actions.batch = Some(run.clone());
    let work = move |status: &jobs::Progress| {
        // The engine has its own counters and its own cancel. This loop connects them with the status bar.
        std::thread::scope(|scope| {
            let work = scope.spawn(|| batch::run(&job, &progress));
            while !work.is_finished() {
                let (done, _, total) = progress.counts();
                if !status.step(done, total) {
                    progress.cancel();
                }
                std::thread::sleep(LOOK);
            }
            work.join().unwrap_or_else(|_| Err("The batch stopped because of an internal error.".into()))
        })
    };
    let end = run.clone();
    jobs::start_with(st, if plan { "Check files" } else { "Batch" }, work, move |st, result| {
        let result = result.map(|v| Rc::new(Report::read(&v)));
        // The person does not see the list while the window is hidden.
        if !plan && !st.headless && st.dialog_ref::<Batch>().is_none() {
            let keep = matches!(&result, Ok(r) if r.failed > 0);
            match &result {
                Ok(r) if keep => st.error(format!("Batch: {}. Open Batch again to see the list.", r.summary())),
                Ok(r) => st.info(format!("Batch: {}.", r.summary())),
                Err(e) => st.error(e.clone()),
            }
            // A newer batch keeps its place.
            if st.panels.actions.batch.as_ref().is_none_or(|b| Rc::ptr_eq(b, &end)) {
                st.panels.actions.batch = keep.then(|| end.clone());
            }
        }
        *end.result.borrow_mut() = Some(result);
    });
    Ok(run)
}

pub struct Batch {
    /// Position in the list of all actions. None changes only the format.
    action: Option<usize>,
    subfolders: bool,
    stop: bool,
    run: Option<Rc<Run>>,
    /// The reason why the batch did not start.
    problem: Option<String>,
    /// The window closes and the batch goes on.
    hide: bool,
}

/// Opens the window with the active action, or with the batch that runs now or that ended while the window was hidden.
pub fn open(st: &mut AppState) {
    let run = st.panels.actions.batch.clone();
    if run.is_none() {
        let folder = st.session().io.default_output("batch").display().to_string();
        st.panels.actions.files = Files::new(&folder, "{name}", 0);
    }
    let action = actions::active_index(st);
    st.open_dialog(Batch { action, subfolders: false, stop: false, run, problem: None, hide: false });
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
        if self.is_running() {
            return;
        }
        let params = self.params(st, plan);
        (self.run, self.problem) = match start(st, &params, plan) {
            Ok(run) => (Some(run), None),
            Err(e) => {
                st.panels.actions.batch = None;
                (None, Some(e))
            }
        };
    }

    fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.is_running())
    }

    fn report(&self) -> Option<Rc<Report>> {
        self.run.as_ref()?.result.borrow().as_ref()?.as_ref().ok().cloned()
    }

    fn error(&self) -> Option<String> {
        self.problem.clone().or_else(|| self.run.as_ref()?.result.borrow().as_ref()?.as_ref().err().cloned())
    }

    fn is_done(&self) -> bool {
        self.report().is_some_and(|r| !r.plan)
    }

    /// The list belongs to the old settings. A batch that runs now keeps its own settings.
    fn forget_result(&mut self) {
        if !self.is_running() {
            self.run = None;
        }
    }

    fn settings(&self, ui: &Ui) -> El {
        let mut options = vec!["No action, only the format".to_string()];
        options.extend(actions::names(ui.s).into_iter().map(|(set, action)| format!("{action} ({set})")));
        let now = self.action.map_or(0, |i| i + 1).min(options.len() - 1);
        let action = ui.select_inline("batch-action", &options, Some(now), SIDE_W, |st, i| {
            st.with_dialog::<Batch>(|d, _| {
                d.action = i.checked_sub(1);
                d.forget_result();
            });
        });
        let f = &ui.s.panels.actions.files;
        let source = folder_field(ui, "batch-source", "Source folder", SIDE_W, &f.source, |f| &mut f.source);
        let deep = ui.switch_row("batch-subfolders", "Include subfolders", self.subfolders, |st, on| {
            st.with_dialog::<Batch>(|d, _| {
                d.subfolders = on;
                d.forget_result();
            });
        });
        let stop =
            ui.segmented("batch-error", &["Go on", "Stop"], self.stop as usize, SIDE_W, |st, i| st.with_dialog::<Batch>(|d, _| d.stop = i == 1));
        col()
            .w(SIDE_W)
            .gap(12.0)
            .child(field(ui, "Action", SIDE_W, action))
            .child(col().w(SIDE_W).gap(4.0).child(source).child(deep))
            .child(output_fields(ui, SIDE_W, "photo"))
            .child(field(ui, "After an error", SIDE_W, stop))
    }

    /// The counters of a batch that runs now, with the name of the file.
    fn running(ui: &Ui, run: &Run) -> El {
        let t = ui.t;
        let (done, failed, _) = run.progress.counts();
        let total = run.files.len();
        let mut head = row().w(LIST_W).h(size::BUTTON_H).items_center().justify_between().child(ui.label(format!("{done} of {total} files")));
        let now = if run.progress.is_cancelled() {
            "Stops after the files that run now".to_string()
        } else {
            let progress = run.progress.clone();
            head = head.child(ui.btn("batch-stop", "Cancel batch", Button::Quiet).on_press(move |_: &mut AppState| progress.cancel()));
            run.current().map(file_name).unwrap_or_default()
        };
        let share = (done as f32 / total.max(1) as f32).min(1.0);
        let bar = el()
            .size(LIST_W, 4.0)
            .radius(2.0)
            .fill(t.track)
            .child(el().absolute(0.0, 0.0).size((LIST_W * share).round(), 4.0).radius(2.0).fill(t.accent));
        let mut out = col()
            .key("batch-progress")
            .role("status")
            .w(LIST_W)
            .gap(8.0)
            .child(head)
            .child(bar)
            .child(ui.label2(measure::fit_middle(&now, LIST_W, 12.0, 450.0)));
        if failed > 0 {
            let text = if failed == 1 { "1 file has an error".to_string() } else { format!("{failed} files have an error") };
            out = out.child(row().gap(6.0).items_center().child(ui.icon(&icons::WARNING, 14.0, t.danger)).child(ui.text(text, TY_SMALL, t.danger)));
        }
        out.child(ui.paragraph("Hide the window to continue your work. The list of the files comes at the end.", LIST_W))
    }

    fn results(&self, ui: &Ui) -> El {
        let t = ui.t;
        let check = |kind| ui.btn("batch-check", "Check files", kind).on_press(|st: &mut AppState| st.with_dialog::<Batch>(|d, st| d.run(st, true)));
        let mut out = col().w(LIST_W).gap(8.0);
        if let Some(run) = self.run.as_ref().filter(|r| r.is_running()) {
            return out.child(Self::running(ui, run));
        }
        if let Some(e) = self.error() {
            out = out.child(problem_line(ui, &e, LIST_W));
        }
        let Some(r) = self.report() else {
            return out.child(ui.empty(
                "No files yet",
                "A check lists the files and their new names. It writes nothing.",
                Some(check(Button::Secondary)),
            ));
        };
        let head = row().w(LIST_W).h(size::BUTTON_H).items_center().justify_between().child(ui.label(measure::fit(
            &r.summary(),
            LIST_W - 100.0,
            12.0,
            450.0,
        )));
        out = out.child(head.child(check(Button::Quiet)));
        for (i, l) in r.lines.iter().take(MAX_ROWS).enumerate() {
            let sign = match (l.failed, r.plan) {
                (true, _) => ui.icon(&icons::WARNING, 14.0, t.danger),
                (false, true) => el().size(14.0, 14.0),
                (false, false) => ui.icon(&icons::CHECK, 14.0, t.ok),
            };
            let detail =
                if l.failed { ui.paragraph(&l.detail, LIST_W - 22.0) } else { ui.hint(measure::fit_middle(&l.detail, LIST_W - 22.0, 11.0, 450.0)) };
            out =
                out.child(
                    row().key(format!("batch-file-{i}")).role("listitem").w(LIST_W).gap(8.0).child(sign).child(
                        col().w(LIST_W - 22.0).gap(2.0).child(ui.label(measure::fit_middle(&l.file, LIST_W - 22.0, 12.0, 450.0))).child(detail),
                    ),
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
        self.is_done() || (!self.is_running() && !f.source.text.trim().is_empty() && f.is_complete(st))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        if self.run.as_ref().is_some_and(|r| r.is_running() && !r.plan) {
            return Some(ui.btn("batch-hide", "Hide window", Button::Quiet).help("The batch goes on. The status bar shows it.").on_press(
                |st: &mut AppState| {
                    st.with_dialog::<Batch>(|d, _| d.hide = true);
                    st.cancel_dialog();
                },
            ));
        }
        let again =
            || ui.btn("batch-again", "Run again", Button::Quiet).on_press(|st: &mut AppState| st.with_dialog::<Batch>(|d, st| d.run(st, false)));
        self.is_done().then(again)
    }

    /// Cancel also stops the batch. Files that are complete stay in the folder.
    fn cancel(&mut self, st: &mut AppState) {
        if self.hide {
            return;
        }
        if let Some(run) = &self.run {
            run.progress.cancel();
        }
        st.panels.actions.batch = None;
    }

    fn view(&self, ui: &Ui) -> El {
        let line = el().w(1.0).h(H).fill(ui.t.line);
        row().w(W).gap(12.0).child(self.settings(ui)).child(line).child(self.results(ui))
    }

    /// The first press runs the batch and keeps the window open for the list of results. The second press closes it.
    fn confirm(&mut self, st: &mut AppState) -> bool {
        if self.is_done() {
            st.panels.actions.batch = None;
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
    vec![("batch", scene_settings), ("batch-running", scene_running), ("batch-results", scene_results)]
}

fn scene_settings(st: &mut AppState) {
    actions::scene_recorded(st);
    open(st);
    let f = &mut st.panels.actions.files;
    f.source = TextEdit::new("/home/person/Pictures/Coast");
    f.pattern = TextEdit::new("{name}_{index:03}");
}

fn show_run(st: &mut AppState, files: &[&str], result: Option<Report>) -> Arc<batch::Progress> {
    let progress = Arc::new(batch::Progress::default());
    let files = files.iter().map(|f| f.to_string()).collect();
    let run = Run { progress: progress.clone(), files, plan: false, result: RefCell::new(result.map(|r| Ok(Rc::new(r)))) };
    st.with_dialog::<Batch>(|d, _| d.run = Some(Rc::new(run)));
    progress
}

fn scene_running(st: &mut AppState) {
    scene_settings(st);
    let progress = show_run(st, &["coast at dusk.png", "harbor.tif", "old scan.psd", "pier.jpg", "rocks.png"], None);
    progress.done.store(3, Ordering::Relaxed);
    progress.failed.store(1, Ordering::Relaxed);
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
    show_run(st, &[], Some(Report { total: lines.len(), failed: 1, not_run: 0, lines, plan: false }));
}

#[cfg(test)]
mod tests {
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::session::StudioSession;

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
        assert!(d.error().is_some() && d.report().is_none() && !d.is_running());
        st.cancel_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn a_batch_writes_a_file_for_each_picture_and_lists_an_error() {
        let mut st = AppState::new(true);
        let dir = std::env::temp_dir().join(format!("rattlecraft-batch-window-{}", std::process::id()));
        let (from, to) = (dir.join("in"), dir.join("out"));
        std::fs::create_dir_all(&from).unwrap();
        for name in ["a.png", "c.png"] {
            StudioSession::new_blank(name, 3, 2, Rgba8::new(200, 40, 10, 255)).save_path(from.join(name), &json!({})).unwrap();
        }
        std::fs::write(from.join("b.png"), b"this is not a picture").unwrap();
        open(&mut st);
        st.with_dialog::<Batch>(|d, _| d.action = None);
        let f = &mut st.panels.actions.files;
        (f.source, f.folder) = (TextEdit::new(from.display().to_string()), TextEdit::new(to.display().to_string()));
        f.format = PNG;
        st.confirm_dialog();
        let r = st.dialog_ref::<Batch>().and_then(Batch::report).expect("the window shows the list");
        assert_eq!((r.total, r.failed, r.not_run, r.plan), (3, 1, 0, false));
        assert!(r.lines.iter().any(|l| l.failed && l.file == "b.png"), "{:?}", r.lines);
        assert!(to.join("a.png").is_file() && to.join("c.png").is_file());
        // The second press closes the window and forgets the list.
        st.confirm_dialog();
        assert!(st.dialog.is_none() && st.panels.actions.batch.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hidden_window_keeps_the_batch_and_cancel_stops_it() {
        let mut st = AppState::new(true);
        open(&mut st);
        let progress = show_run(&mut st, &["in/a.png", "in/b.png"], None);
        st.with_dialog::<Batch>(|d, st| st.panels.actions.batch = d.run.clone());
        let d = st.dialog_ref::<Batch>().unwrap();
        assert!(d.is_running() && !d.can_confirm(&st));
        assert_eq!(d.run.as_ref().and_then(|r| r.current()), Some("in/a.png"));
        st.with_dialog::<Batch>(|d, _| d.hide = true);
        st.cancel_dialog();
        assert!(st.dialog.is_none() && !progress.is_cancelled());
        // The menu command shows the same batch again.
        open(&mut st);
        assert!(st.dialog_ref::<Batch>().is_some_and(Batch::is_running));
        st.cancel_dialog();
        assert!(progress.is_cancelled() && st.panels.actions.batch.is_none());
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
        assert_eq!(r.summary(), "2 of 3 files, 1 with an error");
        assert_eq!(Report::read(&json!({})).total, 0);
    }
}
