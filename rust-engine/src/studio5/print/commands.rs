//! The commands of the print area: their parameters and their work.

use std::path::PathBuf;
use std::sync::LazyLock;

use serde_json::{Value, json};

use super::layout::{Arrangement, CellFit, Copies, PACKAGES};
use super::output::{self, Arrange, NamedArea, Request};
use super::pdf::DateTime;
use super::preview::{self, PreviewOptions};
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
        v.push(ParamSpec::int("copies", "Copies", Unit::None, 1, 999, 1));
    }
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
    match id {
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

/// True for parameters that are lengths in the unit of the page setup.
pub fn is_length(spec: &ParamSpec) -> bool {
    matches!(spec.kind, ParamKind::Float { max, .. } if max == 1_000_000.0)
}
