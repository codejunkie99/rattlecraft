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
static PACKAGE_KEYS: LazyLock<Vec<&'static str>> = LazyLock::new(|| PACKAGES.iter().map(|p| p.0).chain(["grid", "custom"]).collect());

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
const ACTIONS: &[&str] =
    &["show", "refresh", "pause", "resume", "hold", "release", "cancel", "retry", "moveUp", "moveDown", "moveTo", "setPrinter", "clearHistory"];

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
    let mut v = vec![ParamSpec::int("limit", "Total ink limit", Unit::Percent, 1, 3100, 300), ParamSpec::file("path", "Map file", &["png"], true)];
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
    static PRINT: LazyLock<Vec<ParamSpec>> =
        LazyLock::new(|| [target_specs(true), PageSetup::default().specs(), OutputOptions::default().specs()].concat());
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
    static SUBMIT: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| PRINT.iter().filter(|s| !["destination", "path"].contains(&s.key)).copied().collect());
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
                if action == "retry" {
                    q.retry(io, id)?
                } else {
                    q.release(io, id)?
                }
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
        warnings.push(format!(
            "The total ink is above {limit} percent on {:.2} percent of the image. The largest value is {:.0} percent",
            ink.over, ink.max
        ));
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

#[cfg(test)]
mod tests {
    use super::super::cups::tests::tcp_server;
    use super::super::icc;
    use super::super::pdf::tests::{Reader, numbers, reference, value};
    use super::*;
    use crate::io_policy::IoPolicy;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Mask8;
    use crate::studio_pro3::AlphaChannel;
    use crate::studio5::AreaState;
    use std::path::Path;
    use std::sync::Arc;

    /// A session with its own folder, so no test writes to the folder of the user.
    struct Case {
        s: StudioSession,
        dir: PathBuf,
    }

    impl Case {
        fn new(name: &str, w: u32, h: u32, ppi: u32) -> Self {
            let dir = std::env::temp_dir().join(format!("rc_print_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut s = StudioSession::new_blank("Büro 東京.psd", w, h, Rgba8::new(200, 40, 90, 255));
            s.doc.ppi = ppi;
            s.doc.layers.truncate(1);
            s.v5.print.queue.folder = Some(dir.join("queue"));
            Self { s, dir }
        }

        fn run(&mut self, id: &str, v: Value) -> Result<Value, String> {
            self.s.dispatch(id, &v)
        }

        /// Runs a command with an output path in the folder of the test.
        fn file(&mut self, id: &str, mut v: Value) -> (Value, Vec<u8>) {
            let path = self.dir.join("ä out.pdf");
            v["path"] = json!(path.to_str().unwrap());
            let out = self.run(id, v).unwrap();
            assert_eq!((out["ok"].as_bool(), out["path"].as_str()), (Some(true), path.to_str()));
            let data = std::fs::read(path).unwrap();
            assert_eq!(out["bytes"], data.len());
            (out, data)
        }

        fn error(&mut self, id: &str, v: Value) -> String {
            let (dirty, history) = (self.s.dirty, self.s.v5.print.setup.clone());
            let e = self.run(id, v).unwrap_err();
            assert_eq!((self.s.dirty, &self.s.v5.print.setup), (dirty, &history), "a failure changes nothing");
            e
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn page_box(page: &str, key: &str) -> Vec<f64> {
        numbers(&value(page, key))
    }

    fn near(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }

    #[test]
    fn each_command_accepts_its_own_defaults() {
        let mut c = Case::new("defaults", 90, 60, 100);
        let ids = COMMANDS.iter().map(|k| k.id).chain(["file.print", "file.submitPrintJob", "file.printQueue"]);
        for id in ids {
            let list = params(id);
            assert!(!list.is_empty(), "{id}");
            let mut all = serde_json::Map::new();
            for p in list {
                all.insert(
                    p.key.into(),
                    match &p.kind {
                        ParamKind::Int { default, .. } => json!(default),
                        ParamKind::Float { default, .. } => json!(default),
                        ParamKind::Bool { default } => json!(default),
                        ParamKind::Choice { options, default } => json!(options[*default]),
                        _ => continue,
                    },
                );
            }
            let all = Value::Object(all);
            assert_eq!(setup::check(list, &all), Ok(Vec::new()), "{id}");
            if ["file.print.printers", "file.printOneCopy", "file.printQueue", "file.submitPrintJob"].contains(&id) {
                continue;
            }
            let ext = if id == "file.print.preview" || id == "file.print.inkCoverage" { "png" } else { "pdf" };
            let mut v = all.clone();
            v["path"] = json!(c.dir.join(format!("x.{ext}")).to_str());
            if id == "file.pageSetup" {
                v.as_object_mut().unwrap().remove("path");
            }
            let r = c.run(id, v).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(r["ok"], true, "{id}");
        }
    }

    #[test]
    fn export_has_the_physical_size_of_the_document() {
        let mut c = Case::new("size", 300, 600, 300);
        let (out, data) = c.file("file.export.exportPdf", json!({}));
        assert_eq!((out["pageWidth"].as_f64(), out["pageHeight"].as_f64()), (Some(1.0), Some(2.0)));
        assert_eq!((out["ppi"].as_f64(), out["colorSpace"].as_str(), out["bitDepth"].as_i64()), (Some(300.0), Some("ICC sRGB"), Some(8)));
        let r = Reader::new(&data);
        let page = &r.pages()[0];
        assert!(near(&page_box(page, "MediaBox"), &[0.0, 0.0, 72.0, 144.0]));
        let image = r.images(page)[0];
        assert_eq!(value(&r.dict(image), "Width"), "300");
        assert_eq!(r.stream(image)[..6], [200, 40, 90, 200, 40, 90]);
        // The same document with another resolution has another size.
        c.s.doc.ppi = 72;
        let (_, data) = c.file("file.export.exportPdf", json!({}));
        assert!(near(&page_box(&Reader::new(&data).pages()[0], "MediaBox"), &[0.0, 0.0, 300.0, 600.0]));
    }

    #[test]
    fn a_document_with_one_pixel_works_everywhere() {
        let mut c = Case::new("one", 1, 1, 72);
        for id in ["file.export.exportPdf", "file.print", "file.printTiles", "file.print.picturePackage", "file.export.separations"] {
            let path = c.dir.join("one.pdf");
            c.run(id, json!({"path": path.to_str()})).unwrap_or_else(|e| panic!("{id}: {e}"));
            Reader::new(&std::fs::read(&path).unwrap());
        }
        let v = c.run("file.print.inkCoverage", json!({"path": c.dir.join("one.png").to_str()})).unwrap();
        assert_eq!(v["ok"], true);
    }

    #[test]
    fn print_uses_the_saved_setup_and_the_parameters_win() {
        let mut c = Case::new("setup", 400, 200, 100);
        // Without a setup: Letter, and the large image shrinks to the margins only when necessary.
        let (out, data) = c.file("file.print", json!({}));
        assert_eq!((out["pageWidth"].as_f64(), out["pageHeight"].as_f64(), out["scale"].as_f64()), (Some(8.5), Some(11.0), Some(100.0)));
        assert!(near(&page_box(&Reader::new(&data).pages()[0], "MediaBox"), &[0.0, 0.0, 612.0, 792.0]));
        let set =
            c.run("file.pageSetup", json!({"paper": "a4", "orientation": "landscape", "units": "mm", "scaleMode": "fit", "marginLeft": 20})).unwrap();
        assert_eq!((set["pageWidth"].as_f64(), set["pageHeight"].as_f64()), (Some(297.0), Some(210.0)));
        assert_eq!(set["setup"]["paper"], "A4");
        assert!(c.s.dirty, "the page setup is a part of the project");
        let (out, _) = c.file("file.print", json!({}));
        assert_eq!(out["pageWidth"].as_f64(), Some(297.0));
        let (out, _) = c.file("file.print", json!({"orientation": "portrait"}));
        assert_eq!(out["pageWidth"].as_f64(), Some(210.0));
        // A parameter of one print does not change the setup.
        let (out, _) = c.file("file.print", json!({}));
        assert_eq!(out["pageWidth"].as_f64(), Some(297.0));
        // The project file keeps the setup.
        let chunks = c.s.v5.print.save_chunks();
        let mut other = Case::new("setup2", 10, 10, 72);
        other.s.v5.print.load_chunks(&chunks).unwrap();
        // The file has lengths in the unit of the setup with 6 decimals, so the values in points can differ by 1e-6.
        assert_eq!(other.s.v5.print.setup.to_json(), c.s.v5.print.setup.to_json());
        let out = c.run("file.pageSetup", json!({"reset": true})).unwrap();
        assert_eq!(out["setup"]["paper"], "Letter");
    }

    #[test]
    fn an_impossible_setup_changes_nothing() {
        let mut c = Case::new("impossible", 40, 20, 100);
        let e = c.error("file.pageSetup", json!({"marginLeft": 5, "marginRight": 5}));
        assert!(!e.is_empty());
        for (v, key) in [
            (json!({"paper": 7}), "paper"),
            (json!({"paper": "a99"}), "paper"),
            (json!({"scale": "big"}), "scale"),
            (json!({"scale": -4}), "scale"),
            (json!({"marginTop": -1}), "marginTop"),
            (json!({"cornerCropMarks": "yes"}), "cornerCropMarks"),
            (json!({"background": 12}), "background"),
        ] {
            let e = c.error("file.pageSetup", v.clone());
            assert!(e.contains(key), "{v}: {e}");
            let e = c.error("file.print", v);
            assert!(e.contains(key), "{e}");
        }
        let v = c.run("file.pageSetup", json!({"noSuchKey": 1})).unwrap();
        assert!(v["warnings"].to_string().contains("noSuchKey"));
    }

    #[test]
    fn marks_make_the_sheet_larger_than_the_trim_box() {
        let mut c = Case::new("marks", 200, 100, 100);
        let marks = json!({"bleed": 0.125, "cornerCropMarks": true, "registrationMarks": true, "colorBars": true, "labels": true});
        let (_, data) = c.file("file.export.exportPdf", marks);
        let r = Reader::new(&data);
        let page = &r.pages()[0];
        let (media, bleed, trim) = (page_box(page, "MediaBox"), page_box(page, "BleedBox"), page_box(page, "TrimBox"));
        // The bleed is a part of the image, so the cut removes 0.125 inch at each side.
        assert!((trim[2] - trim[0] - 126.0).abs() < 0.01 && (trim[3] - trim[1] - 54.0).abs() < 0.01, "{trim:?}");
        assert!(near(&bleed, &[trim[0] - 9.0, trim[1] - 9.0, trim[2] + 9.0, trim[3] + 9.0]), "{bleed:?}");
        assert!(media[0] <= bleed[0] && media[2] >= bleed[2] && media[2] > bleed[2] + 5.0, "{media:?}");
        assert!(r.content(page).contains(" l\n"), "the marks are lines");
    }

    #[test]
    fn areas_and_the_selection_choose_the_pixels() {
        let mut c = Case::new("areas", 40, 30, 72);
        let sizes = json!({"areas": [{"x": 0, "y": 0, "w": 10, "h": 20}, {"name": "ü", "x": 30, "y": 10, "w": 10, "h": 5}]});
        let (out, data) = c.file("file.export.exportPdf", sizes);
        assert_eq!(out["pages"], 2);
        let r = Reader::new(&data);
        let pages = r.pages();
        assert!(near(&page_box(&pages[0], "MediaBox"), &[0.0, 0.0, 10.0, 20.0]));
        assert!(near(&page_box(&pages[1], "MediaBox"), &[0.0, 0.0, 10.0, 5.0]));
        for bad in [json!([{"x": 0, "y": 0, "w": 41, "h": 1}]), json!([{"x": 0, "y": 0, "w": 0, "h": 1}]), json!([{"x": 0}]), json!([7]), json!("x")]
        {
            assert!(!c.error("file.export.exportPdf", json!({"areas": bad})).is_empty());
        }
        assert!(!c.error("file.print", json!({"area": "selection"})).is_empty(), "there is no selection");
        c.s.doc.has_selection = true;
        c.s.doc.selection = Mask8::new(40, 30, 0);
        for y in 4..9 {
            for x in 6..18 {
                c.s.doc.selection.data[y * 40 + x] = 255;
            }
        }
        let (_, data) = c.file("file.export.exportPdf", json!({"area": "selection"}));
        let r = Reader::new(&data);
        assert!(near(&page_box(&r.pages()[0], "MediaBox"), &[0.0, 0.0, 12.0, 5.0]));
    }

    #[test]
    fn a_press_profile_gives_an_output_intent() {
        let mut c = Case::new("press", 8, 6, 72);
        let (out, data) = c.file("file.export.exportPdf", json!({"colorSpace": "cmyk"}));
        assert_eq!((out["colorSpace"].as_str(), out["outputIntent"].as_bool()), (Some("CMYK"), Some(false)));
        let r = Reader::new(&data);
        assert!(!r.root().contains("OutputIntents"));
        let image = r.images(&r.pages()[0])[0];
        assert!(r.dict(image).contains("/DeviceCMYK"));
        assert_eq!(r.stream(image).len(), 8 * 6 * 4);
        c.s.v5.color.press_profile = Some(Arc::new(icc::tests::stub(b"prtr", b"CMYK", "Test press")));
        let request = json!({"colorSpace": "cmyk"});
        // A stub has no color tables. The color area can refuse it. The file is then not written.
        if let Ok(out) = c.run("file.export.exportPdf", {
            let mut v = request.clone();
            v["path"] = json!(c.dir.join("p.pdf").to_str());
            v
        }) {
            assert_eq!(out["outputIntent"], true);
            let data = std::fs::read(c.dir.join("p.pdf")).unwrap();
            let r = Reader::new(&data);
            assert!(r.root().contains("OutputIntents"));
        }
        // An RGB profile is not a press profile.
        c.s.v5.color.press_profile = Some(Arc::new(icc::tests::stub(b"mntr", b"RGB ", "Screen")));
        if let Ok(out) = c.run("file.export.exportPdf", json!({"colorSpace": "cmyk", "path": c.dir.join("p.pdf").to_str()})) {
            assert_eq!(out["outputIntent"], false);
            assert!(out["warnings"].to_string().contains("press profile"));
        }
    }

    #[test]
    fn spot_channels_become_inks() {
        let mut c = Case::new("spots", 10, 4, 72);
        let mut mask = Mask8::new(10, 4, 0);
        mask.data[3] = 255;
        c.s.alpha_channels.push(AlphaChannel { name: "Gold ä".into(), mask, visible: true, tint: Rgba8::new(200, 160, 40, 255) });
        let e = c.error("file.export.exportPdf", json!({"spotChannels": "Gold ä"}));
        assert!(e.contains("cmyk"), "{e}");
        let e = c.error("file.export.exportPdf", json!({"spotChannels": ["Silver"], "colorSpace": "cmyk"}));
        assert!(e.contains("Silver") && e.contains("Gold ä"), "{e}");
        let (out, data) = c.file("file.export.exportPdf", json!({"spotChannels": "Gold ä", "colorSpace": "cmyk"}));
        assert!(out["colorSpace"].as_str().unwrap().contains("Gold ä"));
        let r = Reader::new(&data);
        let image = r.images(&r.pages()[0])[0];
        let px = r.stream(image);
        assert_eq!(px.len(), 10 * 4 * 5);
        assert_eq!((px[3 * 5 + 4], px[4 * 5 + 4]), (255, 0));
        let (out, data) = c.file("file.export.separations", json!({"spotChannels": "Gold ä"}));
        assert_eq!(out["ok"], true);
        assert_eq!(Reader::new(&data).pages().len(), 5);
        let (_, data) = c.file("file.export.separations", json!({"spotChannels": "Gold ä", "inks": "Black, gold ä"}));
        assert_eq!(Reader::new(&data).pages().len(), 2);
        let e = c.error("file.export.separations", json!({"inks": "Pink"}));
        assert!(e.contains("Pink") && e.contains("Cyan"), "{e}");
    }

    #[test]
    fn transparency_bits_and_resolution_follow_the_options() {
        let mut c = Case::new("options", 200, 100, 200);
        c.s.doc.layers[0].opacity = 128;
        let (_, flat) = c.file("file.export.exportPdf", json!({}));
        let r = Reader::new(&flat);
        assert!(!r.dict(r.images(&r.pages()[0])[0]).contains("SMask"));
        let (_, soft) = c.file("file.export.exportPdf", json!({"transparency": "softMask"}));
        let r = Reader::new(&soft);
        let d = r.dict(r.images(&r.pages()[0])[0]);
        let mask = r.stream(reference(&d, "SMask"));
        assert!((mask[0] as i32 - 128).abs() <= 1 && mask.len() == 200 * 100, "{}", mask[0]);
        let (out, deep) = c.file("file.export.exportPdf", json!({"bitDepth": "16"}));
        assert_eq!(out["bitDepth"], 16);
        let r = Reader::new(&deep);
        assert_eq!(value(&r.dict(r.images(&r.pages()[0])[0]), "BitsPerComponent"), "16");
        let (out, _) = c.file("file.export.exportPdf", json!({"bitDepth": "16", "compression": "jpeg"}));
        assert!(out["bitDepth"] == 8 && out["warnings"].to_string().contains("8 bits"));
        // The pixels shrink and the page keeps its size.
        let (out, small) = c.file("file.export.exportPdf", json!({"maxPpi": 50}));
        assert_eq!(out["pageWidth"].as_f64(), Some(1.0));
        let r = Reader::new(&small);
        assert_eq!(value(&r.dict(r.images(&r.pages()[0])[0]), "Width"), "50");
    }

    #[test]
    fn tiles_and_packages_have_the_expected_pages() {
        let mut c = Case::new("tiles", 1440, 1000, 72);
        let (out, data) = c.file("file.printTiles", json!({"pagesWide": 3, "overlap": 0.5}));
        assert_eq!(out["columns"], 3);
        let pages = Reader::new(&data).pages().len();
        assert_eq!(pages as u64, out["rows"].as_u64().unwrap() * 3);
        let (out, data) = c.file("file.print.picturePackage", json!({"package": "grid", "rows": 2, "columns": 3}));
        assert_eq!(out["pages"], 1);
        let r = Reader::new(&data);
        let page = &r.pages()[0];
        assert_eq!(r.content(page).matches(" Do\n").count(), 6);
        assert_eq!(r.images(page).len(), 1, "the pixels are in the file one time");
        let (_, data) = c.file("file.print.picturePackage", json!({"sizes": [{"count": 2, "w": 3, "h": 2}]}));
        assert_eq!(Reader::new(&data).content(&Reader::new(&data).pages()[0]).matches(" Do\n").count(), 2);
        assert!(!c.error("file.print.picturePackage", json!({"package": "custom"})).is_empty());
        assert!(!c.error("file.print.picturePackage", json!({"sizes": [{"count": 2, "w": 50, "h": 50}]})).is_empty());
    }

    #[test]
    fn a_confined_session_stays_in_its_folder() {
        let mut c = Case::new("confined", 20, 20, 72);
        c.s.io = IoPolicy::confined(&c.dir, &c.dir).unwrap();
        c.s.v5.print.queue.folder = None;
        let e = c.error("file.print", json!({"path": "/etc/x.pdf"}));
        assert!(!e.is_empty() && !Path::new("/etc/x.pdf").exists());
        for id in ["file.print.printers", "file.printOneCopy"] {
            assert!(c.error(id, json!({})).contains("confined"));
        }
        for id in
            ["file.print", "file.export.exportPdf", "file.printTiles", "file.print.picturePackage", "file.export.separations", "file.print.preview"]
        {
            let v = c.run(id, json!({})).unwrap_or_else(|e| panic!("{id}: {e}"));
            let path = v["path"].as_str().unwrap_or_else(|| panic!("{id} {v}"));
            assert!(Path::new(path).starts_with(std::fs::canonicalize(&c.dir).unwrap()), "{id}: {path}");
        }
        let job = c.run("file.submitPrintJob", json!({})).unwrap();
        assert!(Path::new(job["path"].as_str().unwrap()).starts_with(std::fs::canonicalize(&c.dir).unwrap()));
    }

    #[test]
    fn a_job_goes_to_the_print_server_and_can_be_cancelled() {
        let mut c = Case::new("job", 100, 50, 100);
        let (server, seen) = tcp_server();
        c.s.v5.print.queue.server = Some(server);
        let list = c.run("file.print.printers", json!({"printer": "Color"})).unwrap();
        assert_eq!((list["printers"].as_array().unwrap().len(), list["chosen"].as_str()), (2, Some("Color")));
        assert!(c.error("file.print.printers", json!({"printer": "Nope"})).contains("Laser"));
        let job = c.run("file.print", json!({"destination": "printer", "copies": 2, "paper": "a4", "sides": "two-sided-long-edge"})).unwrap();
        assert_eq!((job["state"].as_str(), job["id"].as_u64(), job["remote"].as_str()), (Some("printing"), Some(1), Some("41")));
        {
            let s = seen.lock().unwrap();
            assert!(s.jobs[0].0.ends_with("/Color"));
            // The server has the complete file.
            Reader::new(&s.jobs[0].2);
        }
        let q = c.run("file.printQueue", json!({"action": "cancel", "id": 1})).unwrap();
        assert_eq!((q["jobs"][0]["state"].as_str(), q["ui_action"].as_str()), (Some("cancelled"), Some("printQueue")));
        assert_eq!(seen.lock().unwrap().cancelled, [41]);
        assert!(!Path::new(job["path"].as_str().unwrap()).exists());
        // The old queue dialog changes only its own list. The next command cancels the job.
        let job = c.run("file.submitPrintJob", json!({})).unwrap();
        let path = PathBuf::from(job["path"].as_str().unwrap());
        assert!(path.exists());
        c.s.print_queue.jobs.last_mut().unwrap().status = crate::studio_pro4::PrintJobStatus::Cancelled;
        c.run("file.printQueue", json!({})).unwrap();
        assert!(!path.exists() && seen.lock().unwrap().cancelled.len() == 2);
        // Finished jobs leave the list, and the old list stays correct.
        seen.lock().unwrap().state = 9;
        c.run("file.printOneCopy", json!({})).unwrap();
        let q = c.run("file.printQueue", json!({"action": "refresh"})).unwrap();
        assert_eq!(q["jobs"][2]["state"], "done");
        let q = c.run("file.printQueue", json!({"action": "clearHistory"})).unwrap();
        assert_eq!((q["removed"].as_u64(), q["jobs"].as_array().unwrap().len()), (Some(3), 0));
    }

    #[test]
    fn the_queue_works_without_a_printer() {
        let mut c = Case::new("noprinter", 30, 30, 72);
        for i in 1..=3 {
            let job = c.run("file.submitPrintJob", json!({"copies": i})).unwrap();
            assert_eq!((job["id"].as_u64(), job["state"].as_str()), (Some(i), Some("waiting")));
            assert!(Path::new(&c.s.print_queue.jobs.last().unwrap().spool_path).exists());
        }
        let q = c.run("file.printQueue", json!({"action": "moveTo", "id": 3, "place": 1})).unwrap();
        assert_eq!(q["jobs"][0]["id"], 3);
        let q = c.run("file.printQueue", json!({"action": "moveDown", "id": 3})).unwrap();
        assert_eq!(q["jobs"][1]["id"], 3);
        let q = c.run("file.printQueue", json!({"action": "hold", "id": 1})).unwrap();
        assert_eq!(q["jobs"][0]["state"], "held");
        c.run("file.printQueue", json!({"action": "release", "id": 1})).unwrap();
        assert_eq!(c.run("file.printQueue", json!({"action": "pause"})).unwrap()["paused"], true);
        assert!(c.error("file.printQueue", json!({"action": "hold"})).contains("id"));
        assert!(c.error("file.printQueue", json!({"action": "cancel", "id": 77})).contains("77"));
        assert!(c.error("file.printQueue", json!({"action": "explode"})).contains("action"));
        // A second session sees the same jobs.
        let mut d = Case::new("noprinter2", 5, 5, 72);
        d.s.v5.print.queue.folder = c.s.v5.print.queue.folder.clone();
        assert_eq!(super::queue(&mut d.s).jobs.len(), 3);
        // An unreachable server makes the job fail with a reason, and the job stays.
        let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        c.s.v5.print.queue.server = Some(super::super::ipp::Endpoint::Tcp("127.0.0.1".into(), closed));
        c.run("file.printQueue", json!({"action": "resume"})).unwrap();
        let e = c.run("file.print", json!({"destination": "printer", "printer": "P"})).unwrap_err();
        assert!(e.contains("Cannot connect") && e.contains("job 4"), "{e}");
    }

    #[test]
    fn separations_have_one_plate_for_each_ink() {
        let mut c = Case::new("plates", 60, 30, 100);
        let (out, data) = c.file("file.export.separations", json!({}));
        assert_eq!(out["ok"], true);
        assert_eq!(Reader::new(&data).pages().len(), 4);
        let (_, data) = c.file("file.export.separations", json!({"screen": "halftone", "deviceResolution": 600, "frequency": 60}));
        let r = Reader::new(&data);
        let d = r.dict(r.images(&r.pages()[0])[0]);
        assert_eq!((value(&d, "Width"), value(&d, "BitsPerComponent")), ("360".into(), "1".into()));
        for (format, kind) in [("png", image::ImageFormat::Png), ("tiff", image::ImageFormat::Tiff)] {
            let path = c.dir.join(format!("plate.{format}"));
            let out = c.run("file.export.separations", json!({"path": path.to_str(), "format": format})).unwrap();
            let files = out["files"].as_array().unwrap();
            assert_eq!(files.len(), 4);
            for f in files {
                let data = std::fs::read(f.as_str().unwrap()).unwrap();
                let i = image::load_from_memory_with_format(&data, kind).unwrap();
                assert_eq!((i.width(), i.height()), (60, 30));
            }
        }
        assert!(c.error("file.export.separations", json!({"screen": "halftone", "frequency": 900, "deviceResolution": 600})).contains("frequency"));
        assert!(c.error("file.export.separations", json!({"screens": [{"ink": "Cyan", "shape": "star"}]})).contains("shape"));
        let v = c.run("file.print.inkCoverage", json!({"limit": 10, "path": c.dir.join("c.png").to_str()})).unwrap();
        assert!(v["max"].as_f64().unwrap() > 10.0, "{v}");
        assert!(c.dir.join("c.png").exists());
    }

    #[test]
    fn the_preview_command_shows_a_page() {
        let mut c = Case::new("preview", 144, 72, 72);
        let path = c.dir.join("p.png");
        let v = json!({"path": path.to_str(), "maxWidth": 400, "maxHeight": 400, "command": "file.export.exportPdf", "showMargins": false});
        let out = c.run("file.print.preview", v).unwrap();
        assert_eq!((out["width"].as_u64(), out["height"].as_u64()), (Some(400), Some(200)));
        let i = image::load_from_memory(&std::fs::read(&path).unwrap()).unwrap().to_rgba8();
        assert_eq!(i.get_pixel(200, 100).0, [200, 40, 90, 255]);
        assert!(c.error("file.print.preview", json!({"page": 2})).contains("1 pages"));
        assert!(!c.error("file.print.preview", json!({"maxWidth": 4})).is_empty());
    }

    #[test]
    fn save_as_pdf_keeps_the_resolution() {
        let c = Case::new("saveas", 144, 72, 144);
        let none = json!({});
        let q = SaveRequest { ext: "pdf", quality: 90, scale_pct: 50, params: &none };
        let data = save_as_pdf(&c.s, &q).unwrap();
        let r = Reader::new(&data);
        assert!(near(&page_box(&r.pages()[0], "MediaBox"), &[0.0, 0.0, 36.0, 18.0]));
        assert_eq!(value(&r.dict(r.images(&r.pages()[0])[0]), "Width"), "72");
    }

    /// Pixels with known values: (x, y) has the color (4 x, 4 y, 90) in a grid of 64 x 48.
    fn known_pixels(s: &mut Surface) {
        let w = s.w as usize;
        for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[(i % w * 4) as u8, (i / w * 4) as u8, 90, 255]);
        }
    }

    /// Writes files for the checks with other programs. See `docs/studio5/print.md`.
    /// The environment variable `PRINT_SAMPLES` names the folder.
    #[test]
    #[ignore = "makes sample files and measures the time, but checks nothing"]
    fn write_sample_files() {
        let Some(dir) = std::env::var_os("PRINT_SAMPLES").map(PathBuf::from) else { return };
        let mut c = Case::new("samples", 64, 48, 72);
        for l in &mut c.s.doc.layers {
            known_pixels(&mut l.pixels);
        }
        let mut facts = serde_json::Map::new();
        let run = |c: &mut Case, name: &str, id: &str, mut v: Value, facts: &mut serde_json::Map<String, Value>| {
            v["path"] = json!(dir.join(name).to_str());
            let out = c.run(id, v).unwrap_or_else(|e| panic!("{name}: {e}"));
            facts.insert(name.into(), out);
        };
        let export = "file.export.exportPdf";
        run(&mut c, "rgb.pdf", export, json!({"colorSpace": "rgb"}), &mut facts);
        run(&mut c, "icc.pdf", export, json!({}), &mut facts);
        run(&mut c, "icc16.pdf", export, json!({"bitDepth": "16"}), &mut facts);
        run(&mut c, "gray.pdf", export, json!({"colorSpace": "gray"}), &mut facts);
        run(&mut c, "cmyk.pdf", export, json!({"colorSpace": "cmyk"}), &mut facts);
        run(&mut c, "jpeg.pdf", export, json!({"colorSpace": "rgb", "compression": "jpeg", "quality": 100}), &mut facts);
        run(&mut c, "jpeg_cmyk.pdf", export, json!({"colorSpace": "cmyk", "compression": "jpeg", "quality": 100}), &mut facts);
        run(&mut c, "jpeg_gray.pdf", export, json!({"colorSpace": "gray", "compression": "jpeg", "quality": 100}), &mut facts);
        let areas: Vec<Value> = (0..40).map(|i| json!({"name": format!("Seite {i} ä"), "x": i, "y": i % 8, "w": 10 + i % 5, "h": 7})).collect();
        run(&mut c, "areas.pdf", export, json!({"colorSpace": "rgb", "areas": areas}), &mut facts);
        let marks = json!({"colorSpace": "rgb", "bleed": 0.125, "cornerCropMarks": true, "centerCropMarks": true, "registrationMarks": true,
            "colorBars": true, "labels": true, "description": true, "descriptionText": "Prüfung 東京", "background": "#3050A0"});
        run(&mut c, "marks.pdf", export, marks, &mut facts);
        run(
            &mut c,
            "marks.png",
            "file.print.preview",
            json!({"command": export, "maxWidth": 1000, "maxHeight": 1000, "showMargins": false, "colorSpace": "rgb",
            "bleed": 0.125, "cornerCropMarks": true, "centerCropMarks": true, "registrationMarks": true, "colorBars": true, "labels": true,
            "description": true, "descriptionText": "Prüfung 東京", "background": "#3050A0"}),
            &mut facts,
        );
        run(&mut c, "film.pdf", export, json!({"colorSpace": "rgb", "negative": true, "emulsionDown": true}), &mut facts);
        run(&mut c, "print.pdf", "file.print", json!({"colorSpace": "rgb", "paper": "a4", "scaleMode": "percent", "scale": 200}), &mut facts);
        run(
            &mut c,
            "tiles.pdf",
            "file.printTiles",
            json!({"colorSpace": "rgb", "paper": "a5", "scaleMode": "percent", "scale": 1000, "overlap": 0.25}),
            &mut facts,
        );
        run(
            &mut c,
            "package.pdf",
            "file.print.picturePackage",
            json!({"colorSpace": "rgb", "sizes": [{"count": 2, "w": 3, "h": 4}, {"count": 3, "w": 2, "h": 1.5}]}),
            &mut facts,
        );
        run(&mut c, "plates.pdf", "file.export.separations", json!({}), &mut facts);
        run(&mut c, "halftone.pdf", "file.export.separations", json!({"screen": "halftone", "deviceResolution": 600, "frequency": 60}), &mut facts);
        run(&mut c, "plates.png", "file.export.separations", json!({}), &mut facts);
        run(&mut c, "plates.tif", "file.export.separations", json!({}), &mut facts);
        let mut mask = Mask8::new(64, 48, 0);
        mask.data.iter_mut().enumerate().for_each(|(i, v)| *v = (i % 64 * 4) as u8);
        c.s.alpha_channels.push(AlphaChannel { name: "Gold ä".into(), mask, visible: true, tint: Rgba8::new(200, 160, 40, 255) });
        run(&mut c, "spots.pdf", export, json!({"colorSpace": "cmyk", "spotChannels": "Gold ä"}), &mut facts);
        c.s.v5.color.press_profile = Some(Arc::new(icc::tests::stub(b"prtr", b"CMYK", "Test press")));
        if let Err(e) = c.run(export, json!({"colorSpace": "cmyk", "path": dir.join("intent.pdf").to_str()})) {
            facts.insert("intent.pdf".into(), json!(e));
        }
        c.s.v5.color.press_profile = None;
        c.s.doc.layers[0].opacity = 128;
        run(&mut c, "soft.pdf", export, json!({"colorSpace": "rgb", "transparency": "softMask"}), &mut facts);
        run(&mut c, "flat.pdf", export, json!({"colorSpace": "rgb", "background": "#0000FF"}), &mut facts);
        let mut one = Case::new("samples1", 1, 1, 72);
        run(&mut one, "one.pdf", export, json!({"colorSpace": "rgb"}), &mut facts);
        let mut even = Case::new("samples2", 1, 1, 72);
        even.s.doc.layers[0].pixels.data.copy_from_slice(&[128, 128, 128, 255]);
        let even_tint = json!({"format": "tiff", "screen": "halftone", "deviceResolution": 1200, "frequency": 75, "paper": "image", "scaleMode": "percent", "scale": 14400});
        run(&mut even, "tint.tif", "file.export.separations", even_tint, &mut facts);
        let thumbs: Vec<(String, Surface)> = (1..=12).map(|i| (format!("Bild {i} ä.png"), known(20 * i, 48))).collect();
        let list: Vec<(String, &Surface)> = thumbs.iter().map(|(n, s)| (n.clone(), s)).collect();
        let contact = super::super::layout::ContactOptions { rows: 3, columns: 3, title: "Übersicht".into(), ..Default::default() };
        let sheet = output::contact_sheet(&PageSetup::default(), &list, &contact, &OutputOptions::default(), None).unwrap();
        std::fs::write(dir.join("contact.pdf"), &sheet.bytes).unwrap();
        facts.insert("contact.pdf".into(), sheet.summary(&PageSetup::default()));

        let mut big = Case::new("samples3", 1920, 1080, 300);
        for l in &mut big.s.doc.layers {
            let s = &mut l.pixels;
            for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
                let (x, y) = ((i % 1920) as f32, (i / 1920) as f32);
                let wave = |a: f32, b: f32| (127.0 + 80.0 * (x * a).sin() * (y * b).cos() + (i * 7919 % 13) as f32) as u8;
                p.copy_from_slice(&[wave(0.011, 0.007), wave(0.005, 0.013), wave(0.017, 0.003), 255]);
            }
        }
        let mut times = serde_json::Map::new();
        for (name, id, v) in [
            ("big_flate.pdf", export, json!({})),
            ("big_flate16.pdf", export, json!({"bitDepth": "16"})),
            ("big_jpeg.pdf", export, json!({"compression": "jpeg"})),
            ("big_cmyk.pdf", export, json!({"colorSpace": "cmyk"})),
            ("big_plates.pdf", "file.export.separations", json!({})),
            ("big_halftone.pdf", "file.export.separations", json!({"screen": "halftone"})),
            ("big_preview.png", "file.print.preview", json!({})),
            ("big_coverage.png", "file.print.inkCoverage", json!({})),
        ] {
            let mut best = f64::INFINITY;
            for _ in 0..3 {
                let start = std::time::Instant::now();
                run(&mut big, name, id, v.clone(), &mut facts);
                best = best.min(start.elapsed().as_secs_f64());
            }
            times.insert(name.into(), json!(best));
        }
        let r = Request::page(PageSetup::default(), OutputOptions::default());
        let images = output::preview_images(&big.s, &r).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..10 {
            let l = output::layout(&big.s, &r).unwrap();
            preview::draw(&l.pages[0], &images.iter().collect::<Vec<_>>(), &PreviewOptions::default()).unwrap();
        }
        times.insert("layout and preview without the composite".into(), json!(start.elapsed().as_secs_f64() / 10.0));
        facts.insert("times".into(), Value::Object(times));
        std::fs::write(dir.join("facts.json"), Value::Object(facts).to_string()).unwrap();
    }

    fn known(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        known_pixels(&mut s);
        s
    }

    #[test]
    fn titles_become_safe_file_names() {
        assert_eq!(file_stem("Büro 東京.psd"), "Büro 東京");
        assert_eq!(file_stem("../a/b:c?.png"), "_a_b_c_");
        assert_eq!(file_stem("v1.2 final version"), "v1.2 final version");
        assert_eq!(file_stem("..."), "print");
        assert_eq!(file_stem(""), "print");
        assert_eq!(file_stem(&"é".repeat(300)).chars().count(), 80);
    }
}
