//! The commands of the print area: their parameters and their work.

use std::path::PathBuf;
use std::sync::LazyLock;

use serde_json::{Value, json};

use super::cups::{self, Backend};
use super::layout::{Arrangement, CellFit, Copies, PACKAGES};
use super::output::{self, Arrange, NamedArea, Output, Request};
use super::pdf::{self, DateTime, PdfOptions};
use super::preview::{self, PreviewOptions};
use super::queue::{Job, JobState, NewJob, Queue};
use super::raster::{Ink, Raster, Space};
use super::separations::{self, DotShape, Screen};
use super::setup::{self, OutputOptions, PageSetup, PaperSize, ScaleMode};
use super::shape::PxRect;
use crate::formats_pro::PrintSettings;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::SaveRequest;
use crate::studio5::params::{ParamKind, ParamSpec, Params, Unit};

const fn command(id: &'static str, label: &'static str, shortcut: Option<&'static str>, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "File", shortcut, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    command("file.pageSetup", "Page Setup…", Some("Shift+Cmd+P"), "Set the paper, margins, scale and printing marks of the document"),
    command("file.printOneCopy", "Print One Copy", Some("Alt+Shift+Cmd+P"), "Print one copy with the saved page setup"),
    command("file.printTiles", "Print Tiles…", None, "Print a poster on many pages with overlap and cut marks"),
    command("file.print.picturePackage", "Picture Package…", None, "Print several copies of the image on one page"),
    command("file.export.exportPdf", "Export PDF…", None, "Write a PDF file with the size and resolution of the document"),
    command("file.print.preview", "Print Preview", None, "Draw a page with the image, the margins and the marks"),
    command("file.export.separations", "Export Separations…", None, "Write one plate for each ink as PDF, PNG or TIFF, with halftone screens"),
    command("file.print.inkCoverage", "Total Ink Coverage…", None, "Measure the sum of all inks and mark the areas above a limit"),
    command("file.print.printers", "Printers…", None, "List the printers of this computer and choose one"),
];

/// The names of the package layouts, and the two free forms.
static PACKAGE_KEYS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| PACKAGES.iter().map(|p| p.0).chain(["grid", "custom"]).collect());

/// The commands that a preview can show.
const PREVIEW_KEYS: &[&str] = &["file.print", "file.printTiles", "file.print.picturePackage", "file.export.exportPdf"];

fn target_specs(printer: bool) -> Vec<ParamSpec> {
    let mut v = vec![ParamSpec::file("path", "File", &["pdf"], true)];
    if printer {
        v.insert(0, ParamSpec::choice("destination", "Print to", &["pdf", "printer"], 0));
        v.push(ParamSpec::text("printer", "Printer", ""));
        v.extend(job_specs());
    }
    v
}

const SIDES: &[&str] = &["one-sided", "two-sided-long-edge", "two-sided-short-edge"];
const COLOR_MODES: &[&str] = &["auto", "color", "monochrome"];

fn job_specs() -> Vec<ParamSpec> {
    vec![
        ParamSpec::int("copies", "Copies", Unit::None, 1, 999, 1),
        ParamSpec::choice("sides", "Sides", SIDES, 0),
        ParamSpec::choice("colorMode", "Color of the printer", COLOR_MODES, 0),
        ParamSpec::bool("hold", "Hold the job in the queue", false),
    ]
}

/// The work that `file.printQueue` can do.
const ACTIONS: &[&str] = &[
    "show", "refresh", "pause", "resume", "hold", "release", "cancel", "retry", "moveUp", "moveDown", "moveTo", "setPrinter", "clearHistory",
];

fn queue_specs() -> Vec<ParamSpec> {
    vec![
        ParamSpec::choice("action", "Action", ACTIONS, 0),
        ParamSpec::int("id", "Job", Unit::None, 0, i32::MAX, 0),
        ParamSpec::int("place", "Place in the list", Unit::None, 1, 5000, 1),
        ParamSpec::text("printer", "Printer", ""),
    ]
}

fn separation_specs() -> Vec<ParamSpec> {
    let angle = |key, label, ink| ParamSpec::float(key, label, Unit::Degrees, -360.0, 360.0, Screen::default_angle(ink) as f32);
    let mut v = vec![
        ParamSpec::file("path", "File", &["pdf", "png", "tif", "tiff"], true),
        ParamSpec::choice("format", "Format", &["pdf", "png", "tiff"], 0),
        ParamSpec::text("inks", "Inks (empty = all)", ""),
        ParamSpec::choice("screen", "Screen", &["continuous", "halftone"], 0),
        ParamSpec::int("deviceResolution", "Device resolution (dpi)", Unit::None, 72, 10_000, 2400),
        ParamSpec::float("frequency", "Screen frequency (lpi)", Unit::None, 1.0, 1000.0, 133.0),
        ParamSpec::choice("dotShape", "Dot shape", DotShape::KEYS, 0),
        angle("angleCyan", "Cyan angle", "Cyan"),
        angle("angleMagenta", "Magenta angle", "Magenta"),
        angle("angleYellow", "Yellow angle", "Yellow"),
        angle("angleBlack", "Black angle", "Black"),
        angle("angleSpot", "Spot ink angle", ""),
        ParamSpec::int("inkLimit", "Total ink limit", Unit::Percent, 1, 3100, 300),
    ];
    v.extend(separations::plate_setup().specs());
    let keep = ["spotChannels", "title", "author", "subject", "keywords"];
    v.extend(OutputOptions::default().specs().into_iter().filter(|s| keep.contains(&s.key)));
    v
}

fn coverage_specs() -> Vec<ParamSpec> {
    let mut v = vec![
        ParamSpec::int("limit", "Total ink limit", Unit::Percent, 1, 3100, 300),
        ParamSpec::file("path", "Map file", &["png"], true),
    ];
    v.extend(PageSetup::default().specs().into_iter().filter(|s| s.key == "area"));
    v.extend(OutputOptions::default().specs().into_iter().filter(|s| s.key == "spotChannels"));
    v
}

fn package_specs() -> Vec<ParamSpec> {
    let mut v = target_specs(true);
    v.extend([
        ParamSpec::choice("package", "Layout", &PACKAGE_KEYS, 0),
        ParamSpec::int("rows", "Rows", Unit::None, 1, 50, 2),
        ParamSpec::int("columns", "Columns", Unit::None, 1, 50, 2),
        ParamSpec::float("gap", "Space between the copies", Unit::None, 0.0, 1_000_000.0, 0.0),
        ParamSpec::bool("fill", "Fill the cells", true),
        ParamSpec::bool("rotate", "Turn the image to fit", true),
    ]);
    let keep = ["area", "cornerCropMarks", "background", "borderWidth", "borderColor", "emulsionDown", "negative"];
    let setup = PageSetup::for_package();
    v.extend(setup.paper_specs().into_iter().filter(|s| s.key != "pageBox"));
    v.extend(setup.specs().into_iter().filter(|s| keep.contains(&s.key)));
    v.extend(OutputOptions::default().specs());
    v
}

fn preview_specs() -> Vec<ParamSpec> {
    vec![
        ParamSpec::choice("command", "Preview of", PREVIEW_KEYS, 0),
        ParamSpec::int("page", "Page", Unit::None, 1, 2000, 1),
        ParamSpec::int("maxWidth", "Largest width", Unit::Pixels, 16, preview::MAX_PREVIEW as i32, 800),
        ParamSpec::int("maxHeight", "Largest height", Unit::Pixels, 16, preview::MAX_PREVIEW as i32, 800),
        ParamSpec::color("paperColor", "Paper color", [255; 3]),
        ParamSpec::bool("showMargins", "Show the margins", true),
        ParamSpec::bool("showBoxes", "Show the cut line and the bleed", false),
        ParamSpec::file("path", "File", &["png"], true),
    ]
}

/// The parameter tables. They are made one time from the default values.
pub fn params(id: &str) -> &'static [ParamSpec] {
    static PRINT: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
        [target_specs(true), PageSetup::default().specs(), OutputOptions::default().specs()].concat()
    });
    static SETUP: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
        let mut v = PageSetup::default().specs();
        v.push(ParamSpec::bool("useForNewDocuments", "Use for new documents", false));
        v.push(ParamSpec::bool("reset", "Start from the default values", false));
        v
    });
    static EXPORT: LazyLock<Vec<ParamSpec>> =
        LazyLock::new(|| [target_specs(false), PageSetup::for_export().specs(), OutputOptions::default().specs()].concat());
    static TILES: LazyLock<Vec<ParamSpec>> =
        LazyLock::new(|| [target_specs(true), PageSetup::for_tiles().tile_specs(), OutputOptions::default().specs()].concat());
    static PACKAGE: LazyLock<Vec<ParamSpec>> = LazyLock::new(package_specs);
    static PREVIEW: LazyLock<Vec<ParamSpec>> = LazyLock::new(preview_specs);
    static SUBMIT: LazyLock<Vec<ParamSpec>> =
        LazyLock::new(|| PRINT.iter().filter(|s| !["destination", "path"].contains(&s.key)).copied().collect());
    static QUEUE: LazyLock<Vec<ParamSpec>> = LazyLock::new(queue_specs);
    static SEPARATIONS: LazyLock<Vec<ParamSpec>> = LazyLock::new(separation_specs);
    static COVERAGE: LazyLock<Vec<ParamSpec>> = LazyLock::new(coverage_specs);
    static PRINTER: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| vec![ParamSpec::text("printer", "Printer", "")]);
    match id {
        "file.submitPrintJob" => &SUBMIT,
        "file.printQueue" => &QUEUE,
        "file.export.separations" => &SEPARATIONS,
        "file.print.inkCoverage" => &COVERAGE,
        "file.printOneCopy" | "file.print.printers" => &PRINTER,
        "file.print" => &PRINT,
        "file.pageSetup" => &SETUP,
        "file.export.exportPdf" => &EXPORT,
        "file.printTiles" => &TILES,
        "file.print.picturePackage" => &PACKAGE,
        "file.print.preview" => &PREVIEW,
        _ => &[],
    }
}

/// The page setup for `file.print`: the setup of the document, or the settings of the old
/// print dialog when only these were changed.
pub fn current_setup(session: &StudioSession) -> PageSetup {
    let (old, setup) = (&session.print_settings, &session.v5.print.setup);
    let d = PrintSettings::default();
    let changed = (old.page_w_pt, old.page_h_pt, old.landscape, old.scale_pct, old.crop_marks)
        != (d.page_w_pt, d.page_h_pt, d.landscape, d.scale_pct, d.crop_marks);
    if !changed || *setup != PageSetup::default() {
        return setup.clone();
    }
    let (w, h) = (old.page_w_pt as f64, old.page_h_pt as f64);
    let mut s = PageSetup {
        paper: super::paper::find_by_size(w, h).map_or(PaperSize::Custom, PaperSize::Named),
        custom: if old.landscape { (h, w) } else { (w, h) },
        orientation: if old.landscape { setup::Orientation::Landscape } else { setup::Orientation::Portrait },
        corner_marks: old.crop_marks,
        scale_mode: ScaleMode::Fit,
        ..PageSetup::default()
    };
    if old.scale_pct != 100 {
        // The old scale is a percentage of the largest size that fits on the page.
        let r = Request::page(s.clone(), OutputOptions::default());
        if let Ok(l) = output::layout(session, &r) {
            s.scale_mode = ScaleMode::Percent;
            s.scale = (l.scale * old.scale_pct as f64).max(0.1);
        }
    }
    s
}

/// Reads the parameters of a command that makes pages. Returns the request and one warning
/// for each parameter that the command does not know.
pub fn request(session: &StudioSession, id: &str, v: &Value) -> Result<(Request, Vec<String>), String> {
    let complex: &[&str] = match id {
        "file.export.exportPdf" => &["areas"],
        "file.print.picturePackage" => &["sizes"],
        "file.export.separations" => &["screens"],
        _ => &[],
    };
    let mut warnings = setup::check(params(id), v)?;
    warnings.retain(|w| !complex.iter().any(|k| w.contains(&format!("`{k}`"))));
    let p = Params(v);
    let saved = current_setup(session);
    // Posters and packages take the paper from the page setup.
    let with_paper = |mut s: PageSetup| {
        s.units = saved.units;
        if saved.paper != PaperSize::Image {
            (s.paper, s.custom) = (saved.paper, saved.custom);
        }
        s
    };
    let (mut setup, mut options, mut arrange) = match id {
        "file.export.exportPdf" => (PageSetup::for_export(), OutputOptions::default(), Arrange::Pages(Vec::new())),
        "file.export.separations" => {
            let options = OutputOptions { color: setup::ColorChoice::Cmyk, ..session.v5.print.output.clone() };
            (separations::plate_setup(), options, Arrange::Pages(Vec::new()))
        }
        "file.printTiles" => (with_paper(PageSetup::for_tiles()), session.v5.print.output.clone(), Arrange::Tiles),
        "file.print.picturePackage" => {
            let empty = Arrange::Package { arrangement: Arrangement::Sizes(Vec::new()), gap: 0.0, fit: CellFit { fill: true, rotate: true } };
            (with_paper(PageSetup::for_package()), session.v5.print.output.clone(), empty)
        }
        _ => (saved.clone(), session.v5.print.output.clone(), Arrange::Pages(Vec::new())),
    };
    setup.merge(v)?;
    options.merge(v)?;
    match &mut arrange {
        Arrange::Pages(list) if complex.contains(&"areas") => *list = read_areas(p)?,
        Arrange::Package { arrangement, gap, fit } => {
            let points = setup.units.points();
            *gap = p.f32("gap", 0.0, 0.0..=1e6)? as f64 * points;
            *fit = CellFit { fill: p.bool("fill", true)?, rotate: p.bool("rotate", true)? };
            let name = p.str_or("package", if p.has("sizes") { "custom" } else { PACKAGES[0].0 })?;
            *arrangement = match name.to_ascii_lowercase().as_str() {
                "grid" => Arrangement::Grid { rows: p.u32("rows", 2, 1..=50)?, columns: p.u32("columns", 2, 1..=50)? },
                "custom" => Arrangement::Sizes(read_sizes(p, points)?),
                _ => {
                    let found = PACKAGES.iter().find(|k| k.0.eq_ignore_ascii_case(name)).ok_or("The package is not known")?;
                    Arrangement::Sizes(found.1.iter().map(|&(count, w, h)| Copies { count, w: w * 72.0, h: h * 72.0 }).collect())
                }
            };
        }
        _ => {}
    }
    Ok((Request { setup, options, arrange }, warnings))
}

fn read_areas(p: Params) -> Result<Vec<NamedArea>, String> {
    let Some(list) = p.array("areas")? else { return Ok(Vec::new()) };
    let max = u32::MAX / 2;
    list.iter()
        .enumerate()
        .map(|(i, v)| {
            let a = Params(v);
            let side = |k: &str, low: u32| {
                if a.has(k) { a.u32(k, 0, low..=max) } else { Err(format!("Missing `{k}`")) }.map_err(|e| format!("Area {}: {e}", i + 1))
            };
            let rect = PxRect::new(side("x", 0)?, side("y", 0)?, side("w", 1)?, side("h", 1)?);
            let name = a.str("name").map_err(|e| format!("Area {}: {e}", i + 1))?.map_or_else(|| (i + 1).to_string(), str::to_string);
            Ok(NamedArea { name, rect })
        })
        .collect()
}

fn read_sizes(p: Params, points: f64) -> Result<Vec<Copies>, String> {
    let list = p.array("sizes")?.filter(|l| !l.is_empty()).ok_or("Missing `sizes`: a list of {count, w, h}")?;
    if list.len() > 1000 {
        return Err("`sizes` has too many entries".into());
    }
    list.iter()
        .map(|v| {
            let s = Params(v);
            let side = |k: &str| s.f32(k, 0.0, 0.0..=1e6).map(|n| n as f64 * points);
            Ok(Copies { count: s.u32("count", 1, 1..=1000)? as usize, w: side("w")?, h: side("h")? })
        })
        .collect()
}

pub fn dispatch(session: &mut StudioSession, id: &str, v: &Value) -> Result<Value, String> {
    match id {
        "file.pageSetup" => page_setup(session, v),
        "file.print" | "file.printTiles" | "file.print.picturePackage" => print(session, id, v),
        "file.export.exportPdf" => {
            let (r, unknown) = request(session, id, v)?;
            let path = Params(v).str("path")?.map_or_else(|| default_path(session, "pdf"), PathBuf::from);
            write_pdf(session, &r, unknown, path)
        }
        "file.print.preview" => show_preview(session, v),
        "file.export.separations" => export_separations(session, v),
        "file.print.inkCoverage" => ink_coverage(session, v),
        "file.print.printers" => list_printers(session, v),
        "file.printOneCopy" => print_one_copy(session, v),
        "file.submitPrintJob" => submit_job(session, v),
        "file.printQueue" => queue_action(session, v),
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// The name of the document with another extension, in the default folder.
pub fn default_path(session: &StudioSession, ext: &str) -> PathBuf {
    session.io.default_output(&format!("{}.{ext}", file_stem(&session.title)))
}

/// A file name from a title: without the extension and without characters that a file system
/// does not accept.
pub fn file_stem(title: &str) -> String {
    let stem = match title.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 7 && e.chars().all(|c| c.is_ascii_alphanumeric()) => s,
        _ => title,
    };
    let clean: String = stem.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).take(80).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() { "print".into() } else { clean }
}

/// Makes a PDF file, writes it and returns the facts about it.
fn write_pdf(session: &StudioSession, r: &Request, unknown: Vec<String>, path: PathBuf) -> Result<Value, String> {
    // A path that is not allowed must fail before the work.
    session.io.resolve_write(&path)?;
    let mut out = output::pdf(session, r, Some(DateTime::now()))?;
    out.warnings.extend(unknown);
    let path = session.io.write(&path, &out.bytes)?;
    let mut v = out.summary(&r.setup);
    v["ok"] = json!(true);
    v["path"] = json!(path.display().to_string());
    v["bytes"] = json!(out.bytes.len());
    Ok(v)
}

fn print(session: &mut StudioSession, id: &str, v: &Value) -> Result<Value, String> {
    let (r, unknown) = request(session, id, v)?;
    let p = Params(v);
    let printer = chosen_printer(session, p)?;
    // A printer name alone is enough. Without both parameters the result is a file.
    if p.str_or("destination", if p.has("printer") && !printer.is_empty() { "printer" } else { "pdf" })?.eq_ignore_ascii_case("printer") {
        let printer = if printer.is_empty() { default_printer(session)? } else { printer };
        let job = add_job(session, &r, unknown, &printer, v)?;
        if job["state"] == "failed" {
            let why = job["message"].as_str().unwrap_or("");
            return Err(format!("The job {} is in the print queue, but it did not print. {why}", job["id"]));
        }
        return Ok(job);
    }
    let path = match id {
        "file.print" => session.configured_path(v, &session.print_settings.out_path),
        _ => Params(v).str("path")?.map_or_else(|| default_path(session, "pdf"), PathBuf::from),
    };
    write_pdf(session, &r, unknown, path)
}

fn page_setup(session: &mut StudioSession, v: &Value) -> Result<Value, String> {
    let unknown = setup::check(params("file.pageSetup"), v)?;
    let p = Params(v);
    let mut setup = if p.bool("reset", false)? { PageSetup::default() } else { current_setup(session) };
    setup.merge(v)?;
    // A setup that is not possible for this document is an error now, not at print time.
    let layout = output::layout(session, &Request::page(setup.clone(), session.v5.print.output.clone()))?;
    let state = &mut session.v5.print;
    let changed = state.setup != setup;
    state.setup = setup.clone();
    let for_new = p.bool("useForNewDocuments", false)?;
    if for_new {
        state.default_setup = setup.clone();
    }
    session.dirty |= changed;
    let mut out = output::layout_summary(&layout, &setup);
    out["ok"] = json!(true);
    out["setup"] = setup.to_json();
    out["useForNewDocuments"] = json!(for_new);
    if let Some(w) = out["warnings"].as_array_mut() {
        w.extend(unknown.into_iter().map(Value::from));
    }
    Ok(out)
}

fn show_preview(session: &StudioSession, v: &Value) -> Result<Value, String> {
    let own = params("file.print.preview");
    let empty = serde_json::Map::new();
    let all = v.as_object().unwrap_or(&empty);
    let (mine, rest): (serde_json::Map<_, _>, serde_json::Map<_, _>) =
        all.iter().map(|(k, v)| (k.clone(), v.clone())).partition(|(k, _)| own.iter().any(|s| s.key == k));
    let mine = Value::Object(mine);
    setup::check(own, &mine)?;
    let p = Params(&mine);
    let id = PREVIEW_KEYS.iter().find(|k| k.eq_ignore_ascii_case(p.str_or("command", "file.print").unwrap_or(""))).copied();
    let (r, unknown) = request(session, id.unwrap_or("file.print"), &Value::Object(rest))?;
    let layout = output::layout(session, &r)?;
    let n = p.u32("page", 1, 1..=2000)? as usize;
    let page = layout.pages.get(n - 1).ok_or_else(|| format!("The layout has {} pages", layout.pages.len()))?;
    let path = p.str("path")?.map_or_else(|| default_path(session, "preview.png"), PathBuf::from);
    session.io.resolve_write(&path)?;
    let paper = p.color("paperColor", crate::rt_core::color::Rgba8::white())?;
    let options = PreviewOptions {
        max_w: p.u32("maxWidth", 800, 16..=preview::MAX_PREVIEW)?,
        max_h: p.u32("maxHeight", 800, 16..=preview::MAX_PREVIEW)?,
        paper: [paper.r, paper.g, paper.b],
        margins: p.bool("showMargins", true)?,
        boxes: p.bool("showBoxes", false)?,
    };
    let images = output::preview_images(session, &r)?;
    let shown = preview::draw(page, &images.iter().collect::<Vec<&Surface>>(), &options)?;
    let png = crate::codecs_io::encode_surface_format(&shown.image, crate::codecs_io::ExportFormat::Png, 100)?;
    let path = session.io.write(&path, &png)?;
    let mut out = output::layout_summary(&layout, &r.setup);
    out["ok"] = json!(true);
    out["page"] = json!(n);
    out["path"] = json!(path.display().to_string());
    out["width"] = json!(shown.image.w);
    out["height"] = json!(shown.image.h);
    out["pixelsPerPoint"] = json!(shown.scale);
    if let Some(w) = out["warnings"].as_array_mut() {
        w.extend(unknown.into_iter().map(Value::from));
    }
    Ok(out)
}

/// The document as a PDF file for Save As and Export As. `scale_pct` changes the pixel size,
/// and the resolution stays the same.
pub fn save_as_pdf(session: &StudioSession, q: &SaveRequest) -> Result<Vec<u8>, String> {
    let setup = PageSetup { scale_mode: ScaleMode::Percent, scale: q.scale_pct.clamp(1, 1600) as f64, ..PageSetup::for_export() };
    let mut options = OutputOptions { quality: q.quality.clamp(1, 100), ..OutputOptions::default() };
    if let Some(all) = q.params.as_object() {
        // Only the output options. Other keys belong to the save command.
        let keys: Vec<&str> = options.specs().iter().map(|s| s.key).collect();
        let own: serde_json::Map<_, _> = all.iter().filter(|(k, _)| keys.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        let own = Value::Object(own);
        setup::check(&options.specs(), &own)?;
        options.merge(&own)?;
    }
    if q.scale_pct < 100 && options.max_ppi == 0.0 {
        options.max_ppi = output::document_ppi(session);
    }
    Ok(output::pdf(session, &Request::page(setup, options), Some(DateTime::now()))?.bytes)
}

/// Reads the print queue from the disk. The UI calls this before it draws the list.
pub fn queue(session: &mut StudioSession) -> &Queue {
    let mut q = std::mem::take(&mut session.v5.print.queue);
    q.reload(&session.io);
    session.v5.print.queue = q;
    &session.v5.print.queue
}

/// Runs `work` with the queue and copies the result to the old list of the session.
fn with_queue<T>(session: &mut StudioSession, work: impl FnOnce(&mut Queue, &StudioSession) -> T) -> T {
    let mut q = std::mem::take(&mut session.v5.print.queue);
    let out = work(&mut q, session);
    for old in &mut session.print_queue.jobs {
        if q.job(old.id).is_ok_and(|j| j.state == JobState::Cancelled) {
            old.status = crate::studio_pro4::PrintJobStatus::Cancelled;
        }
    }
    session.v5.print.queue = q;
    out
}

/// Cancels the jobs that the old queue dialog cancelled only in its own list.
fn take_old_cancels(session: &mut StudioSession) {
    let cancelled = crate::studio_pro4::PrintJobStatus::Cancelled;
    let ids: Vec<u64> = session.print_queue.jobs.iter().filter(|j| j.status == cancelled).map(|j| j.id).collect();
    let server = q_server(session);
    with_queue(session, |q, s| {
        for id in ids {
            if q.job(id).is_ok_and(|j| !j.state.is_finished()) {
                let _ = q.cancel(&s.io, id, &|| connection(s, server.clone()));
            }
        }
    });
}

fn q_server(session: &StudioSession) -> Option<super::ipp::Endpoint> {
    session.v5.print.queue.server.clone()
}

fn connection(session: &StudioSession, server: Option<super::ipp::Endpoint>) -> Result<Box<dyn Backend>, String> {
    cups::connect(&session.io, server.as_ref())
}

/// The printer in the parameters, or the printer that the user chose before. It can be empty.
fn chosen_printer(session: &StudioSession, p: Params) -> Result<String, String> {
    let given = p.str("printer")?.map(str::trim).filter(|t| !t.is_empty());
    Ok(given.map(str::to_string).or_else(|| session.v5.print.printer.clone()).unwrap_or_default())
}

fn default_printer(session: &StudioSession) -> Result<String, String> {
    let list = connection(session, q_server(session))?.printers()?;
    let found = list.iter().find(|p| p.is_default).or(if list.len() == 1 { list.first() } else { None });
    found.map(|p| p.name.clone()).ok_or_else(|| "No printer is chosen and the system has no default printer. Give the parameter `printer`".into())
}

/// Makes the PDF file, puts it in the queue and sends the queue when the job has a printer.
fn add_job(session: &mut StudioSession, r: &Request, unknown: Vec<String>, printer: &str, v: &Value) -> Result<Value, String> {
    let p = Params(v);
    let copies = p.u32("copies", (session.print_queue.copies as u32).max(1), 1..=999)?;
    let mut out: Output = output::pdf(session, r, Some(DateTime::now()))?;
    out.warnings.extend(unknown);
    let page = out.layout.pages.first().ok_or("The document has no page")?;
    // The print system expects the size of the sheet in portrait direction.
    let hmm = |pt: f64| (pt / super::paper::PT_PER_HMM).round().clamp(1.0, 1e9) as i32;
    let (w, h) = (hmm(page.w), hmm(page.h));
    let new = NewJob {
        title: session.title.clone(),
        printer: printer.to_string(),
        copies,
        pages: out.layout.pages.len(),
        paper: r.setup.paper.key().to_string(),
        media: (w.min(h), w.max(h)),
        sides: p.str_or("sides", SIDES[0])?.to_ascii_lowercase(),
        color_mode: p.str_or("colorMode", COLOR_MODES[0])?.to_ascii_lowercase(),
        held: p.bool("hold", false)?,
    };
    let server = q_server(session);
    let job: Job = with_queue(session, |q, s| -> Result<Job, String> {
        let id = q.add(&s.io, new, &out.bytes)?;
        if !printer.is_empty() {
            // The job keeps the message of a failure. The queue shows it.
            let _ = q.process(&s.io, &|| connection(s, server.clone()));
        }
        q.job(id).cloned()
    })?;
    session.print_queue.copies = copies.min(99) as u8;
    session.print_queue.next_id = job.id + 1;
    session.print_queue.jobs.push(crate::studio_pro4::PrintJob {
        id: job.id,
        doc_title: job.title.clone(),
        copies: copies.min(99) as u8,
        paper: job.paper.clone(),
        spool_path: job.spool.display().to_string(),
        bytes: job.bytes,
        status: crate::studio_pro4::PrintJobStatus::Spooled,
    });
    let mut result = out.summary(&r.setup);
    if let (Some(all), Value::Object(facts)) = (result.as_object_mut(), job.to_json()) {
        let pages = all["pages"].clone();
        all.extend(facts);
        all.insert("pages".into(), pages);
        all.insert("ok".into(), json!(job.state != JobState::Failed));
    }
    Ok(result)
}

fn submit_job(session: &mut StudioSession, v: &Value) -> Result<Value, String> {
    take_old_cancels(session);
    let (r, unknown) = request(session, "file.submitPrintJob", v)?;
    let printer = chosen_printer(session, Params(v))?;
    add_job(session, &r, unknown, &printer, v)
}

fn print_one_copy(session: &mut StudioSession, v: &Value) -> Result<Value, String> {
    let unknown = setup::check(params("file.printOneCopy"), v)?;
    let mut printer = chosen_printer(session, Params(v))?;
    if printer.is_empty() {
        printer = default_printer(session)?;
    }
    let r = Request::page(current_setup(session), session.v5.print.output.clone());
    let job = add_job(session, &r, unknown, &printer, &json!({"copies": 1}))?;
    if job["state"] == "failed" {
        let why = job["message"].as_str().unwrap_or("");
        return Err(format!("The job {} is in the print queue, but it did not print. {why}", job["id"]));
    }
    Ok(job)
}

fn list_printers(session: &mut StudioSession, v: &Value) -> Result<Value, String> {
    setup::check(params("file.print.printers"), v)?;
    let backend = connection(session, q_server(session))?;
    let list = backend.printers()?;
    if let Some(name) = Params(v).str("printer")? {
        if name.trim().is_empty() {
            session.v5.print.printer = None;
        } else if list.iter().any(|p| p.name == name.trim()) {
            session.v5.print.printer = Some(name.trim().to_string());
        } else {
            let known: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
            return Err(format!("The printer \"{name}\" does not exist. The printers are: {}", known.join(", ")));
        }
    }
    Ok(json!({
        "ok": true,
        "system": backend.name(),
        "printers": list.iter().map(|p| p.to_json()).collect::<Vec<_>>(),
        "chosen": session.v5.print.printer,
    }))
}

fn queue_action(session: &mut StudioSession, v: &Value) -> Result<Value, String> {
    setup::check(params("file.printQueue"), v)?;
    let p = Params(v);
    let action = p.str_or("action", "show")?.to_ascii_lowercase();
    take_old_cancels(session);
    let id = || match p.u32("id", 0, 0..=i32::MAX as u32)? {
        0 => Err("Missing `id`: the number of the job".to_string()),
        n => Ok(n as u64),
    };
    let server = q_server(session);
    let mut facts = json!({});
    with_queue(session, |q, s| -> Result<(), String> {
        let io = &s.io;
        let connect = || connection(s, server.clone());
        q.reload(io);
        match action.as_str() {
            "pause" => q.set_paused(io, true)?,
            "resume" => {
                q.set_paused(io, false)?;
                facts["sent"] = json!(q.process(io, &connect)?);
            }
            "refresh" => facts["sent"] = json!(q.process(io, &connect)?),
            "hold" => q.hold(io, id()?)?,
            "release" | "retry" => {
                let id = id()?;
                if action == "retry" { q.retry(io, id)? } else { q.release(io, id)? }
                facts["sent"] = json!(q.process(io, &connect)?);
            }
            "cancel" => q.cancel(io, id()?, &connect)?,
            "moveup" | "movedown" | "moveto" => {
                let id = id()?;
                let now = q.jobs.iter().position(|j| j.id == id).ok_or_else(|| format!("The queue has no job {id}"))?;
                let to = match action.as_str() {
                    "moveup" => now.saturating_sub(1),
                    "movedown" => now + 1,
                    _ => p.u32("place", 1, 1..=5000)? as usize - 1,
                };
                facts["place"] = json!(q.move_to(io, id, to)? + 1);
            }
            "setprinter" => {
                q.set_printer(io, id()?, p.required_str("printer")?.trim())?;
                facts["sent"] = json!(q.process(io, &connect)?);
            }
            "clearhistory" => facts["removed"] = json!(q.clear_history(io)?),
            _ => {}
        }
        Ok(())
    })?;
    let q = &session.v5.print.queue;
    let mut out = q.to_json(&q.folder(&session.io));
    out["ok"] = json!(true);
    // The UI opens its queue dialog for this value.
    out["ui_action"] = json!("printQueue");
    if let (Some(all), Value::Object(more)) = (out.as_object_mut(), facts) {
        all.extend(more);
    }
    Ok(out)
}

/// The screen of one ink: the general parameters and an entry in `screens` for this ink.
fn read_screen(p: Params, ink: &str) -> Result<Screen, String> {
    let key = match ink {
        "Cyan" => "angleCyan",
        "Magenta" => "angleMagenta",
        "Yellow" => "angleYellow",
        "Black" => "angleBlack",
        _ => "angleSpot",
    };
    let shape = |p: Params, key: &str, old: DotShape| match p.str(key)? {
        None => Ok(old),
        Some(t) => DotShape::from_key(t).ok_or_else(|| format!("`{key}` must be one of: {}", DotShape::KEYS.join(", "))),
    };
    let mut s = Screen {
        frequency: p.f32("frequency", 133.0, 1.0..=1000.0)? as f64,
        angle: p.f32(key, Screen::default_angle(ink) as f32, -360.0..=360.0)? as f64,
        shape: shape(p, "dotShape", DotShape::Round)?,
    };
    for v in p.array("screens")?.unwrap_or(&[]) {
        let own = Params(v);
        if own.required_str("ink")?.eq_ignore_ascii_case(ink) {
            s.frequency = own.f32("frequency", s.frequency as f32, 1.0..=1000.0)? as f64;
            s.angle = own.f32("angle", s.angle as f32, -360.0..=360.0)? as f64;
            s.shape = shape(own, "shape", s.shape)?;
        }
    }
    Ok(s)
}

fn export_separations(session: &StudioSession, v: &Value) -> Result<Value, String> {
    let id = "file.export.separations";
    let (r, unknown) = request(session, id, v)?;
    let p = Params(v);
    let given = p.str("path")?.map(PathBuf::from);
    let by_name = given.as_ref().and_then(|g| g.extension()?.to_str()).map(str::to_ascii_lowercase);
    let format = match (p.str("format")?, by_name.as_deref()) {
        (Some(f), _) => f.to_ascii_lowercase(),
        (None, Some("png")) => "png".into(),
        (None, Some("tif" | "tiff")) => "tiff".into(),
        _ => "pdf".into(),
    };
    let path = given.unwrap_or_else(|| session.io.default_output(&format!("{}-plates.{format}", file_stem(&session.title))));
    session.io.resolve_write(&path)?;
    let layout = output::layout_with(session, &r, super::marks::Bars::Plate)?;
    let image = output::ink_image(session, &r)?;
    // Read all screens first, so a wrong value fails before the work.
    let screens = image.inks.iter().map(|i| read_screen(p, &i.name)).collect::<Result<Vec<_>, _>>()?;
    let wanted = setup::name_list(p, "inks")?.unwrap_or_default();
    if let Some(w) = wanted.iter().find(|w| !image.inks.iter().any(|i| i.name.eq_ignore_ascii_case(w))) {
        let known: Vec<&str> = image.inks.iter().map(|i| i.name.as_str()).collect();
        return Err(format!("The document has no ink \"{w}\". The inks are: {}", known.join(", ")));
    }
    let chosen: Vec<usize> =
        (0..image.inks.len()).filter(|i| wanted.is_empty() || wanted.iter().any(|w| w.eq_ignore_ascii_case(&image.inks[*i].name))).collect();
    let halftone = p.str_or("screen", "continuous")?.eq_ignore_ascii_case("halftone");
    let device = p.u32("deviceResolution", 2400, 72..=10_000)? as f64;
    let mut inch = (layout.image.0 / 72.0, layout.image.1 / 72.0);
    let rasters: Vec<Raster> = chosen
        .iter()
        .map(|&i| if halftone { separations::halftone(&image, i, inch, device, screens[i]) } else { Ok(separations::plate(&image, i)) })
        .collect::<Result<_, _>>()?;
    let first = rasters.first().ok_or("The document has no ink")?;
    let pixels = (first.w, first.h);
    let ppi = if halftone { device } else { pixels.0 as f64 / inch.0 };
    if halftone {
        // One image pixel is exactly one device pixel.
        inch = (pixels.0 as f64 / device, pixels.1 as f64 / device);
    }
    let label = |i: usize| {
        let (name, s) = (&image.inks[i].name, screens[i]);
        if halftone { format!("{name} — {} lpi, {}°", s.frequency, s.angle) } else { name.clone() }
    };
    let mut files: Vec<(String, usize)> = Vec::new();
    if format == "pdf" {
        let inks: Vec<(usize, Ink, String)> = chosen.iter().map(|&i| (i, image.inks[i].clone(), label(i))).collect();
        let pages = output::plate_pages(session, &r, &inks, pixels, inch)?;
        let options = PdfOptions {
            meta: output::meta(&r.options, &session.title, Some(DateTime::now())),
            compression: setup::Compression::Flate,
            quality: 100,
            space: Space::Gray,
            output_intent: None,
        };
        let data = pdf::write(&pages, &rasters, &options)?;
        files.push((session.io.write(&path, &data)?.display().to_string(), data.len()));
    } else {
        for (raster, &i) in rasters.into_iter().zip(&chosen) {
            let raster = separations::film(raster, r.setup.negative, r.setup.emulsion_down);
            let title = label(i);
            let data = if format == "png" { separations::png(&raster, ppi, &title) } else { separations::tiff(&raster, ppi, &title)? };
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("plate");
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or(&format);
            let file = path.with_file_name(format!("{stem}-{}.{ext}", file_stem(&image.inks[i].name)));
            files.push((session.io.write(&file, &data)?.display().to_string(), data.len()));
        }
    }
    let limit = p.u32("inkLimit", 300, 1..=3100)? as f64;
    let ink = separations::coverage(&image, limit);
    let mut warnings = [layout.warnings.clone(), unknown].concat();
    if ink.over_pixels > 0 {
        warnings.push(format!("The total ink is above {limit} percent on {:.2} percent of the image. The largest value is {:.0} percent", ink.over, ink.max));
    }
    let mut out = output::layout_summary(&layout, &r.setup);
    out["ok"] = json!(true);
    out["format"] = json!(format);
    out["path"] = json!(files[0].0);
    out["bytes"] = json!(files.iter().map(|f| f.1).sum::<usize>());
    out["files"] = json!(files.iter().map(|f| &f.0).collect::<Vec<_>>());
    out["pages"] = json!(chosen.len());
    out["plateWidth"] = json!(pixels.0);
    out["plateHeight"] = json!(pixels.1);
    out["plateResolution"] = json!((ppi * 100.0).round() / 100.0);
    out["maxInk"] = json!((ink.max * 100.0).round() / 100.0);
    out["inks"] = json!(
        chosen
            .iter()
            .map(|&i| {
                let mut k = json!({"name": image.inks[i].name, "average": (ink.inks[i].1 * 100.0).round() / 100.0});
                if halftone {
                    k["frequency"] = json!(screens[i].frequency);
                    k["angle"] = json!(screens[i].angle);
                    k["dotShape"] = json!(screens[i].shape.key());
                }
                k
            })
            .collect::<Vec<_>>()
    );
    out["warnings"] = json!(warnings);
    Ok(out)
}

fn ink_coverage(session: &StudioSession, v: &Value) -> Result<Value, String> {
    let unknown = setup::check(params("file.print.inkCoverage"), v)?;
    let p = Params(v);
    let mut r = Request::page(PageSetup::default(), session.v5.print.output.clone());
    r.setup.merge(v)?;
    r.options.merge(v)?;
    let limit = p.u32("limit", 300, 1..=3100)? as f64;
    let image = output::ink_image(session, &r)?;
    let c = separations::coverage(&image, limit);
    let round = |n: f64| (n * 100.0).round() / 100.0;
    let mut out = json!({
        "ok": true, "limit": limit, "max": round(c.max), "average": round(c.mean), "maxAt": [c.max_at.0, c.max_at.1],
        "overPercent": round(c.over), "overPixels": c.over_pixels, "width": image.w, "height": image.h,
        "inks": c.inks.iter().map(|(n, a)| json!({"name": n, "average": round(*a)})).collect::<Vec<_>>(),
        "warnings": unknown,
    });
    if let Some(path) = p.str("path")? {
        let png = crate::codecs_io::encode_surface_format(&c.map, crate::codecs_io::ExportFormat::Png, 100)?;
        out["path"] = json!(session.io.write(path, &png)?.display().to_string());
        out["bytes"] = json!(png.len());
    }
    Ok(out)
}

/// True for parameters that are lengths in the unit of the page setup.
pub fn is_length(spec: &ParamSpec) -> bool {
    matches!(spec.kind, ParamKind::Float { max, .. } if max == 1_000_000.0)
}
