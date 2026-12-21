//! Batch processing, the Image Processor and droplets.
//!
//! Each file gets its own session, and several files run at the same time. The names of the
//! outputs come in the order of the input, so the result does not depend on the number of
//! workers. A memory limit holds back a file until the files before it are done.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde_json::{Value, json};

use super::expr::{Pattern, Val};
use super::images::{IMAGE_FILES, header_size, open_into};
use super::model::{Action, Library, Step, action_json, library_from_json};
use super::output::{Conflict, Folder, Named, Size, Target, encode, extension, folder_param, listing, parent_of};
use super::player::{OnError, Outcome, PlayOptions, Playback, execute};
use super::scope::{SessionScope, stem};
use super::{metadata, text_param};
use crate::io_policy::IoPolicy;
use crate::rt_core::color::Rgba8;
use crate::session::StudioSession;
use crate::studio5::AreaState;
use crate::studio5::params::Params;

pub const MAX_FILES: usize = 100_000;
const MAX_FOLDER_DEPTH: usize = 16;

/// The state of a running batch. The UI keeps a copy of the `Arc` and reads it from another thread.
#[derive(Debug, Default)]
pub struct Progress {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub failed: AtomicUsize,
    cancelled: AtomicBool,
}

impl Progress {
    /// Stops the batch after the files that run now.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Makes the counters ready for a new batch.
    pub fn reset(&self) {
        self.total.store(0, Ordering::SeqCst);
        self.done.store(0, Ordering::SeqCst);
        self.failed.store(0, Ordering::SeqCst);
        self.cancelled.store(false, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Files that are done, files with an error and all files.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.done.load(Ordering::SeqCst), self.failed.load(Ordering::SeqCst), self.total.load(Ordering::SeqCst))
    }
}

/// One output of each file.
#[derive(Clone, Debug)]
struct Output {
    target: Target,
    dir: PathBuf,
    pattern: Pattern,
}

/// A complete batch. It does not need the session of the caller while it runs.
pub struct Job {
    io: IoPolicy,
    files: Vec<PathBuf>,
    /// The folder of each file below the input folder, for `keepFolders`.
    below: Vec<PathBuf>,
    set: String,
    action: Option<Action>,
    library: Arc<Library>,
    outputs: Vec<Output>,
    conflict: Conflict,
    start: i32,
    date: String,
    metadata: bool,
    stop_at_error: bool,
    dry: bool,
    workers: usize,
    memory: u64,
    depth: u32,
    colors: (Rgba8, Rgba8),
    overwrite_sources: bool,
    log: Option<PathBuf>,
}

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Option<Result<Value, String>> {
    Some(match id {
        "file.automate.batch" => plan(s, p).and_then(|j| start(s, j)),
        "file.automate.imageProcessor" => plan_processor(s, p).and_then(|j| start(s, j)),
        "file.automate.createDroplet" => create_droplet(s, p),
        "file.automate.runDroplet" => run_droplet(s, p),
        _ => return None,
    })
}

fn start(s: &mut StudioSession, job: Job) -> Result<Value, String> {
    // The UI can hold this `Arc` before the batch starts, so the counters start again in place.
    let progress = s.v5.automate.progress.clone();
    progress.reset();
    run(&job, &progress)
}

/// Reads the input files from `files` or from the folder `input`.
fn inputs(s: &StudioSession, p: &Params) -> Result<(Vec<PathBuf>, Vec<PathBuf>, usize), String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut below = Vec::new();
    if let Some(list) = p.array("files")? {
        for v in list {
            files.push(PathBuf::from(v.as_str().ok_or("`files` must be a list of paths")?));
            below.push(PathBuf::new());
        }
    }
    let include: Vec<String> =
        text_param(p, "include")?.map(|t| t.split([';', ',']).map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect()).unwrap_or_default();
    let mut ignored = 0;
    if let Some(dir) = text_param(p, "input")? {
        let deep = p.bool("subfolders", false)?;
        let mut open = vec![(PathBuf::from(dir), PathBuf::new(), 0usize)];
        while let Some((dir, rel, depth)) = open.pop() {
            let mut folders = Vec::new();
            for path in s.io.read_dir(&dir)? {
                let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                if name.starts_with('.') {
                    continue;
                }
                let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let wanted = if include.is_empty() {
                    IMAGE_FILES.contains(&ext.as_str())
                } else {
                    include.iter().any(|f| super::scripts::matches_name(f, &name))
                };
                if wanted && (include.is_empty() || s.io.read_dir(&path).is_err()) {
                    files.push(path);
                    below.push(rel.clone());
                } else if deep && depth < MAX_FOLDER_DEPTH && s.io.read_dir(&path).is_ok() {
                    folders.push((path, rel.join(&name), depth + 1));
                } else {
                    ignored += 1;
                }
                if files.len() > MAX_FILES {
                    return Err(format!("The folder has more than {MAX_FILES} files"));
                }
            }
            // The stack gives the last entry first.
            open.extend(folders.into_iter().rev());
        }
    } else if files.is_empty() && !p.has("files") {
        return Err("Missing `input` (a folder) or `files` (a list of paths)".into());
    }
    if files.len() > MAX_FILES {
        return Err(format!("The list has more than {MAX_FILES} files"));
    }
    Ok((files, below, ignored))
}

/// The image files of a script: `files` or the folder `input`.
pub fn image_list(s: &StudioSession, p: &Params) -> Result<Vec<PathBuf>, String> {
    Ok(inputs(s, p)?.0)
}

/// The work for each file: an action by name, or a list of steps.
fn work(s: &StudioSession, p: &Params) -> Result<(String, Option<Action>), String> {
    if let Some(steps) = p.array("steps")? {
        let steps =
            steps.iter().enumerate().map(|(i, v)| Step::from_json(v).map_err(|e| format!("Step {}: {e}", i + 1))).collect::<Result<Vec<_>, _>>()?;
        return Ok((String::new(), Some(Action::new("Batch", steps))));
    }
    if text_param(p, "action")?.is_none() {
        return Ok((String::new(), None));
    }
    super::actions::action_to_play(s, p).map(|(set, a)| (set, Some(a)))
}

/// Reads the parameters of `file.automate.batch`. A UI can give the result to [`run`] on its own thread.
pub fn plan(s: &StudioSession, p: &Params) -> Result<Job, String> {
    let target = Target::read(p, "jpg")?;
    let pattern = Pattern::parse_name(text_param(p, "pattern")?.unwrap_or("{name}"))?;
    let dir = folder_param(s, p, "output", "batch")?;
    base(s, p, vec![Output { target, dir, pattern }])
}

/// Reads the parameters of `file.automate.imageProcessor`.
pub fn plan_processor(s: &StudioSession, p: &Params) -> Result<Job, String> {
    let root = folder_param(s, p, "output", "image-processor")?;
    let pattern = Pattern::parse_name(text_param(p, "pattern")?.unwrap_or("{name}"))?;
    let mut outputs = Vec::new();
    for (key, ext, on) in [("jpeg", "jpg", true), ("psd", "psd", false), ("tiff", "tiff", false), ("png", "png", false)] {
        if !p.bool(key, on)? {
            continue;
        }
        let size = Size::read(p, &format!("{key}Width"), &format!("{key}Height"))?;
        let target = Target {
            ext: ext.into(),
            quality: p.u32("quality", 90, 1..=100)? as u8,
            size,
            matte: p.color("matte", Rgba8::white())?,
            params: json!({}),
        };
        outputs.push(Output { target, dir: root.join(key.to_uppercase()), pattern: pattern.clone() });
    }
    if outputs.is_empty() {
        return Err("Set at least one of `jpeg`, `psd`, `tiff` and `png`".into());
    }
    base(s, p, outputs)
}

fn base(s: &StudioSession, p: &Params, outputs: Vec<Output>) -> Result<Job, String> {
    let state = &s.v5.automate;
    if state.depth >= super::player::MAX_SESSION_DEPTH {
        return Err("A batch inside a batch is too deep".into());
    }
    let (set, action) = work(s, p)?;
    let (files, below, _) = inputs(s, p)?;
    let keep = p.bool("keepFolders", false)?;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = match p.u32("parallel", 0, 0..=64)? {
        // A web page has one thread for the engine.
        _ if crate::studio5::clock::IN_BROWSER => 1,
        0 => cores.min(8),
        n => n as usize,
    };
    let stop_at_error = match p.str_or("onError", "continue")? {
        "continue" => false,
        "stop" => true,
        _ => return Err("`onError` must be continue or stop".into()),
    };
    Ok(Job {
        io: s.io.clone(),
        below: if keep { below } else { vec![PathBuf::new(); files.len()] },
        files,
        set,
        action,
        library: state.library.clone(),
        outputs,
        conflict: Conflict::read(p)?,
        start: p.i32("start", 1, 0..=1_000_000)?,
        date: p.str_or("date", "")?.to_string(),
        metadata: p.bool("keepMetadata", true)?,
        stop_at_error,
        dry: p.bool("dryRun", false)?,
        workers,
        memory: p.u32("memoryMb", 2048, 64..=1_048_576)? as u64 * (1 << 20),
        depth: state.depth + 1,
        colors: (s.foreground, s.background),
        overwrite_sources: p.bool("overwriteSources", false)?,
        log: text_param(p, "log")?.map(PathBuf::from),
    })
}

/// The result of one file.
#[derive(Clone, Debug, Default)]
struct Report {
    outputs: Vec<Value>,
    error: Option<String>,
    skipped_steps: usize,
    messages: Vec<String>,
    warnings: Vec<String>,
    cancelled: bool,
}

/// Values that the workers share.
struct Shared {
    /// The next file that can get its names.
    turn: usize,
    /// Bytes that the open files need.
    used: u64,
    folders: Vec<(PathBuf, Folder)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A worker that stopped does not leave wrong data here, because each change is one step.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs a batch. The function returns when all files are done or after a cancel.
pub fn run(job: &Job, progress: &Progress) -> Result<Value, String> {
    progress.total.store(job.files.len(), Ordering::SeqCst);
    // All output folders must be possible before the first file starts.
    let mut folders = Vec::new();
    for o in &job.outputs {
        for b in job.below.iter().collect::<HashSet<_>>() {
            let dir = if b.as_os_str().is_empty() { o.dir.clone() } else { o.dir.join(b) };
            if !folders.iter().any(|(d, _): &(PathBuf, Folder)| *d == dir) {
                folders.push((dir.clone(), Folder::new(&job.io, &dir, job.conflict)?));
            }
        }
    }
    if let Some(l) = &job.log {
        job.io.resolve_write(l)?;
    }
    let shared = Mutex::new(Shared { turn: 0, used: 0, folders });
    let changed = Condvar::new();
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let reports: Mutex<Vec<Option<Report>>> = Mutex::new(vec![None; job.files.len()]);
    let sources: HashSet<PathBuf> =
        job.files.iter().filter_map(|f| job.io.resolve_read(f).ok()).map(|p| std::path::absolute(&p).unwrap_or(p)).collect();
    let worker = || {
        loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= job.files.len() {
                break;
            }
            let gate = Gate { shared: &shared, changed: &changed, index: i };
            let report = if progress.is_cancelled() || (job.stop_at_error && failed.load(Ordering::SeqCst)) {
                Report { cancelled: true, ..Report::default() }
            } else {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| one_file(job, i, &gate, &sources)));
                r.unwrap_or_else(|_| Report { error: Some("A step stopped the engine for this file".into()), ..Report::default() })
            };
            gate.pass();
            if report.error.is_some() {
                failed.store(true, Ordering::SeqCst);
                progress.failed.fetch_add(1, Ordering::SeqCst);
            }
            if !report.cancelled {
                progress.done.fetch_add(1, Ordering::SeqCst);
            }
            lock(&reports)[i] = Some(report);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..job.workers.min(job.files.len().max(1)) {
            scope.spawn(worker);
        }
        worker();
    });
    let reports: Vec<Report> = lock(&reports).drain(..).map(Option::unwrap_or_default).collect();
    finish(job, progress, &reports)
}

fn finish(job: &Job, progress: &Progress, reports: &[Report]) -> Result<Value, String> {
    let errors: Vec<Value> =
        job.files.iter().zip(reports).filter_map(|(f, r)| Some(json!({"file": f.display().to_string(), "message": r.error.as_ref()?}))).collect();
    let not_run = reports.iter().filter(|r| r.cancelled).count();
    let files: Vec<Value> = job
        .files
        .iter()
        .zip(reports)
        .map(|(f, r)| {
            let mut v = json!({"file": f.display().to_string(), "ok": r.error.is_none() && !r.cancelled, "outputs": r.outputs});
            if let Some(e) = &r.error {
                v["error"] = json!(e);
            }
            if r.cancelled {
                v["cancelled"] = json!(true);
            }
            if r.skipped_steps > 0 {
                v["skippedSteps"] = json!(r.skipped_steps);
            }
            if !r.messages.is_empty() {
                v["messages"] = json!(r.messages);
            }
            if !r.warnings.is_empty() {
                v["warnings"] = json!(r.warnings);
            }
            v
        })
        .collect();
    let outputs: usize = reports.iter().map(|r| r.outputs.iter().filter(|o| o["written"] == json!(true)).count()).sum();
    let done = reports.iter().filter(|r| r.error.is_none() && !r.cancelled).count();
    let mut result = json!({
        "ok": errors.is_empty() && not_run == 0, "total": job.files.len(), "done": done, "failed": errors.len(), "notRun": not_run,
        "cancelled": progress.is_cancelled(), "outputs": outputs, "errors": errors, "files": files, "dryRun": job.dry, "workers": job.workers,
    });
    if let Some(path) = &job.log {
        let mut text = format!("{} files, {done} done, {} with an error, {not_run} not run\n", job.files.len(), errors.len());
        for (f, r) in job.files.iter().zip(reports) {
            match (&r.error, r.cancelled) {
                (Some(e), _) => text.push_str(&format!("ERROR {}: {}\n", f.display(), e.replace('\n', " "))),
                (None, true) => text.push_str(&format!("NOT RUN {}\n", f.display())),
                _ => {}
            }
            for w in &r.warnings {
                text.push_str(&format!("WARNING {}: {w}\n", f.display()));
            }
        }
        result["log"] = json!(job.io.write(path, text.as_bytes())?.display().to_string());
    }
    Ok(result)
}

/// The place of one file in the queue.
struct Gate<'a> {
    shared: &'a Mutex<Shared>,
    changed: &'a Condvar,
    index: usize,
}

impl Gate<'_> {
    fn wait_for(&self, ready: impl Fn(&Shared) -> bool) -> MutexGuard<'_, Shared> {
        let mut g = lock(self.shared);
        while !ready(&g) {
            g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g
    }

    /// Lets the next file through, also when this file has an error.
    fn pass(&self) {
        let mut g = self.wait_for(|s| s.turn >= self.index);
        if g.turn == self.index {
            g.turn += 1;
        }
        self.changed.notify_all();
    }
}

/// Memory of one open file. It goes back at the end, also after an error.
struct Memory<'a>(&'a Gate<'a>, u64);

impl Drop for Memory<'_> {
    fn drop(&mut self) {
        let mut g = lock(self.0.shared);
        g.used = g.used.saturating_sub(self.1);
        self.0.changed.notify_all();
    }
}

fn one_file(job: &Job, i: usize, gate: &Gate, sources: &HashSet<PathBuf>) -> Report {
    let mut report = Report::default();
    if let Err(e) = file_steps(job, i, gate, sources, &mut report) {
        report.error = Some(e);
    }
    report
}

fn file_steps(job: &Job, i: usize, gate: &Gate, sources: &HashSet<PathBuf>, report: &mut Report) -> Result<(), String> {
    let path = &job.files[i];
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // A file needs about ten times its pixels: layers, undo steps, the flat image and the encoder.
    let need = {
        let bytes = job.io.read(path)?;
        header_size(&name, &bytes).map_or(bytes.len() as u64 * 20, |(w, h)| w as u64 * h as u64 * 40).min(job.memory)
    };
    // The files before this one have priority. The first file in the queue always runs.
    lock_memory(gate, need, job.memory);
    let _memory = Memory(gate, need);

    let mut s = StudioSession::new_blank(name.clone(), 1, 1, Rgba8::transparent());
    s.io = job.io.clone();
    (s.foreground, s.background) = job.colors;
    s.v5.automate.library = job.library.clone();
    s.v5.automate.depth = job.depth;
    super::legacy::push(&mut s);
    let bytes = open_into(&mut s, path)?;
    let mut upright = metadata::orientation(&bytes) == 1;
    if !upright {
        metadata::turn_upright(&mut s, &bytes)?;
        upright = true;
    }
    if let Some(action) = &job.action {
        let mut playback = Playback::new(job.library.clone(), &job.set, action, PlayOptions::unattended(OnError::Undo));
        let outcome = execute(&mut s, &mut playback)?;
        if let Outcome::Failed(n) = outcome {
            return Err(n.error(&action.name));
        }
        report.skipped_steps = playback.skipped.len();
        report.warnings.extend(playback.skipped.iter().take(20).map(|n| n.error(&action.name)));
        report.messages.extend(playback.messages.iter().take(20).map(|n| n.message.clone()));
    }

    // Encode first, because the name can have the size of the result.
    let mut encoded = Vec::new();
    for o in &job.outputs {
        let size = o.target.size.apply(s.doc.w, s.doc.h);
        let (w, h) = size.crop.map_or((size.w, size.h), |c| (c.2, c.3));
        let scope = SessionScope::new(&s)
            .with("name", Val::text(stem(&name)))
            .with("ext", Val::text(Path::new(&name).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()))
            .with("index", Val::num(job.start as f64 + i as f64))
            .with("count", Val::num(job.files.len() as f64))
            .with("width", Val::num(w))
            .with("height", Val::num(h))
            .with("date", Val::text(job.date.clone()))
            .with("format", Val::text(o.target.ext.clone()))
            .with("folder", Val::text(parent_of(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
            .with("action", Val::text(job.action.as_ref().map(|a| a.name.clone()).unwrap_or_default()));
        let out_name = o.pattern.file_name(&scope)?;
        let mut data = None;
        if !job.dry {
            let mut e = encode(&mut s, &o.target)?;
            if job.metadata {
                let (b, notes) = metadata::carry(&bytes, e.bytes, &o.target.ext, e.w, e.h, upright);
                e.bytes = b;
                report.warnings.extend(notes);
            }
            data = Some(e);
        }
        encoded.push((o, out_name, w, h, data));
    }
    let names: Vec<Named> = {
        let mut g = gate.wait_for(|x| x.turn >= i);
        encoded
            .iter()
            .map(|(o, n, ..)| {
                let dir = if job.below[i].as_os_str().is_empty() { o.dir.clone() } else { o.dir.join(&job.below[i]) };
                match g.folders.iter_mut().find(|(d, _)| *d == dir) {
                    Some((_, f)) => f.name(n, &o.target.ext),
                    None => Named::Skip(dir),
                }
            })
            .collect()
    };
    gate.pass();
    for ((o, _, w, h, data), named) in encoded.into_iter().zip(names) {
        let mut v = json!({"width": w, "height": h, "format": o.target.ext, "written": false});
        let target = match named {
            Named::Skip(p) => {
                v["path"] = json!(p.display().to_string());
                v["exists"] = json!(true);
                report.outputs.push(v);
                continue;
            }
            Named::Write(p) => p,
        };
        v["path"] = json!(target.display().to_string());
        let real = job.io.resolve_write(&target)?;
        if !job.overwrite_sources && sources.contains(&std::path::absolute(&real).unwrap_or(real)) {
            return Err(format!("The output {} is an input file. Use another folder, another name, or set `overwriteSources`.", target.display()));
        }
        if let Some(e) = data {
            let written = job.io.write(&target, &e.bytes)?;
            v["path"] = json!(written.display().to_string());
            v["bytes"] = json!(e.bytes.len());
            v["written"] = json!(true);
            (v["width"], v["height"]) = (json!(e.w), json!(e.h));
        }
        report.outputs.push(v);
    }
    Ok(())
}

fn lock_memory(gate: &Gate, need: u64, limit: u64) {
    let mut g = gate.wait_for(|s| s.used == 0 || s.used + need <= limit || s.turn >= gate.index);
    g.used += need;
}

/// Writes an action and the settings of a batch into one file.
fn create_droplet(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (set, action) = work(s, p)?;
    let action = action.ok_or("Missing `action` or `steps`")?;
    // The check finds wrong settings now and not when the droplet runs.
    let mut settings = p.0.as_object().cloned().unwrap_or_default();
    for key in ["path", "action", "set", "steps", "files", "input"] {
        settings.remove(key);
    }
    let mut test = settings.clone();
    test.insert("files".into(), json!([]));
    plan(s, &Params(&Value::Object(test)))?;
    let file = json!({
        "type": "rattlecraft-droplet", "version": 1, "set": set, "action": action_json(None, &action),
        // The other actions of the library, because the action can play them.
        "library": super::model::library_to_sets(&s.v5.automate.library), "settings": settings,
    });
    let path =
        text_param(p, "path")?.map_or_else(|| s.io.default_output(&format!("{}.droplet.json", super::expr::safe_name(&action.name))), PathBuf::from);
    let text = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    let written = s.io.write(&path, &text)?;
    let shown = written.display().to_string();
    let call = json!({"path": shown, "files": ["<image>"]});
    Ok(json!({
        "ok": true, "path": shown, "bytes": text.len(), "action": action.name, "steps": super::model::count_steps(&action.steps),
        "command": "file.automate.runDroplet", "params": call,
        "cli": format!("rattlecraft-cli run <image> --cmd file.automate.runDroplet --params '{call}' --out <any-output.png>"),
    }))
}

fn run_droplet(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = text_param(p, "path")?.ok_or("Missing `path` of the droplet")?;
    let text = s.io.read_to_string(path)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("The droplet is not valid JSON: {e}"))?;
    if v.get("type").and_then(Value::as_str) != Some("rattlecraft-droplet") {
        return Err("This file is not a droplet".into());
    }
    if v.get("version").and_then(Value::as_u64) != Some(1) {
        return Err("This version cannot read the droplet. It comes from a newer program.".into());
    }
    let library = library_from_json(v.get("library").unwrap_or(&json!([])), "Actions")?;
    let one = library_from_json(&json!([v.get("action").ok_or("The droplet has no action")?]), "Droplet")?;
    let action = one.sets.into_iter().flat_map(|x| x.actions).next().ok_or("The droplet has no action")?;
    // The caller can change each setting, for example the output folder.
    let mut settings = v.get("settings").and_then(Value::as_object).cloned().unwrap_or_default();
    for (k, x) in p.0.as_object().into_iter().flatten().filter(|(k, _)| !matches!(k.as_str(), "path" | "action" | "set" | "steps")) {
        settings.insert(k.clone(), x.clone());
    }
    let mut job = plan(s, &Params(&Value::Object(settings)))?;
    job.set = v.get("set").and_then(Value::as_str).unwrap_or("").to_string();
    job.action = Some(action);
    job.library = Arc::new(library);
    start(s, job)
}

/// Checks a folder for the dialog: the number of files that a batch would read.
pub fn count_inputs(s: &StudioSession, params: &Value) -> Result<usize, String> {
    Ok(inputs(s, &Params(params))?.0.len())
}

/// True when a folder exists. The dialog uses it before a batch starts.
pub fn folder_exists(io: &IoPolicy, dir: &Path) -> bool {
    matches!(listing(io, dir), Ok(Some(_)))
}

/// The extension of a format name, for the UI.
pub fn format_extension(name: &str) -> Result<String, String> {
    extension(name)
}

/// Clears the document state of a copied session state.
pub fn forget_document(state: &mut super::State, doc: &crate::rt_core::doc::Document) {
    state.on_document_replaced(doc);
}
