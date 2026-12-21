//! Commands of the preset library: list, import, export, edit, and use of a preset.

use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::colors::{SwatchColor, hex};
use super::gradients::{self, Gradient, ToolColors, pixel};
use super::library::{self, Library, Named, OWN_GROUP, Shelf};
use super::patterns::{self, Pattern};
use super::scale::{self, Kernel};
use super::styles;
use super::swatches::{self, Swatch};
use super::tones;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::edit::edit_active;
use crate::studio5::params::{ParamSpec, Params, Unit};

const KINDS: &[&str] = &["swatches", "gradients", "patterns"];
const SHAPES: &[&str] = &["linear", "radial", "angle", "reflected", "diamond"];

macro_rules! command {
    ($id:literal, $label:literal, $menu:literal, $description:literal) => {
        CommandSpec { id: $id, label: $label, menu: $menu, shortcut: None, description: $description }
    };
}

pub const COMMANDS: &[CommandSpec] = &[
    command!("presets.list", "List Presets", "Window", "List the groups and the presets of the library"),
    command!(
        "presets.import",
        "Import Presets…",
        "Edit",
        "Import swatches, gradients, patterns, layer styles, shapes, curves, levels, hue, channel mixer and lookup tables"
    ),
    command!("presets.export", "Export Presets…", "Edit", "Export swatches, gradients or patterns to a file of another editor"),
    command!("presets.rename", "Rename Preset…", "Edit", "Rename a preset or a preset group"),
    command!("presets.delete", "Delete Preset", "Edit", "Delete a preset or a preset group from the library"),
    command!("presets.move", "Move Preset…", "Edit", "Move a preset to another position or group"),
    command!("presets.newGroup", "New Preset Group…", "Edit", "Add an empty preset group"),
    command!("presets.reset", "Reset Presets", "Edit", "Restore the built-in presets of one kind"),
];

/// The file extensions of `presets.import`.
const IMPORT: &[&str] = &["aco", "act", "ase", "gpl", "pal", "grd", "ggr", "pat", "asl", "csh", "acv", "alv", "ahu", "cha", "cube", "3dl", "look"];
const KIND: ParamSpec = ParamSpec::choice("kind", "Presets", KINDS, 0);
const INDEX: ParamSpec = ParamSpec::int("index", "Index", Unit::None, -1, 20_000, -1);
const GROUP: ParamSpec = ParamSpec::text("group", "Group", "");

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "presets.list" => const { &[KIND, GROUP] },
        "presets.import" => const { &[ParamSpec::file("path", "Preset file", IMPORT, false), ParamSpec::text("group", "Group", "")] },
        "presets.export" => {
            const {
                &[
                    KIND,
                    ParamSpec::file("path", "File", &["aco", "act", "ase", "gpl", "pal", "grd", "ggr", "svg", "css", "pat"], true),
                    GROUP,
                    INDEX,
                    ParamSpec::choice("palFormat", "PAL format", &["jasc", "riff"], 0),
                    ParamSpec::choice("patFormat", "PAT format", &["photoshop", "gimp"], 0),
                ]
            }
        }
        "presets.rename" => const { &[KIND, INDEX, GROUP, ParamSpec::text("name", "New name", "")] },
        "presets.delete" => const { &[KIND, INDEX, GROUP] },
        "presets.move" => const { &[KIND, INDEX, ParamSpec::int("to", "New position", Unit::None, 0, 20_000, 0), GROUP] },
        "presets.newGroup" => const { &[KIND, ParamSpec::text("name", "Name", "")] },
        "presets.reset" => const { &[KIND] },
        "presets.addSwatch" => const { &[ParamSpec::text("name", "Name", ""), GROUP] },
        "presets.applyGradient" => {
            const {
                &[
                    ParamSpec::int("index", "Gradient", Unit::None, 0, 20_000, 0),
                    ParamSpec::choice("shape", "Shape", SHAPES, 0),
                    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 90.0),
                    ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1000.0, 100.0),
                    ParamSpec::bool("reverse", "Reverse", false),
                    ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
                ]
            }
        }
        "presets.fillPattern" => {
            const {
                &[
                    ParamSpec::int("index", "Pattern", Unit::None, 0, 20_000, 0),
                    ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1000.0, 100.0),
                    ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 86.27),
                ]
            }
        }
        "presets.exportAco" => const { &[ParamSpec::file("path", "Swatch file", &["aco"], true), GROUP] },
        "presets.exportGrd" => const { &[ParamSpec::file("path", "Gradient file", &["grd"], true), GROUP, INDEX] },
        "presets.exportPat" => const { &[ParamSpec::file("path", "Pattern file", &["pat"], true), GROUP, INDEX] },
        _ => &[],
    }
}

/// Text that is not empty. A dialog sends an empty text for a field without a value.
fn text<'a>(p: &Params<'a>, key: &str) -> Result<Option<&'a str>, String> {
    Ok(p.str(key)?.filter(|s| !s.trim().is_empty()))
}

fn index(p: &Params) -> Result<Option<usize>, String> {
    Ok(usize::try_from(p.i32("index", -1, -1..=20_000)?).ok())
}

/// Runs the same code for the shelf of one kind.
macro_rules! with_shelf {
    ($lib:expr, $kind:expr, $shelf:ident => $body:expr) => {
        match $kind {
            "gradients" => {
                let $shelf = &mut $lib.gradients;
                $body
            }
            "patterns" => {
                let $shelf = &mut $lib.patterns;
                $body
            }
            _ => {
                let $shelf = &mut $lib.swatches;
                $body
            }
        }
    };
}

fn kind<'a>(p: &Params<'a>) -> Result<&'a str, String> {
    let k = p.str_or("kind", KINDS[0])?;
    if KINDS.contains(&k) { Ok(k) } else { Err(format!("`kind` must be one of: {}", KINDS.join(", "))) }
}

/// Changes a copy of the library and installs it only if the change succeeds.
fn change<R>(session: &mut StudioSession, f: impl FnOnce(&mut Library) -> Result<R, String>) -> Result<R, String> {
    let mut lib = session.v5.formats.library.clone();
    let out = f(Arc::make_mut(&mut lib))?;
    session.v5.formats.library = lib;
    let tools = ToolColors::new(session.foreground, session.background);
    library::mirror(session, &tools);
    Ok(out)
}

/// The items that an export command selects: one item, one group or all.
fn selected<T: Named>(shelf: &Shelf<T>, p: &Params) -> Result<Vec<T>, String> {
    let items: Vec<T> = if let Some(i) = index(p)? {
        vec![shelf.get(i).cloned().ok_or_else(|| format!("There is no preset with the index {i}"))?]
    } else if let Some(g) = text(p, "group")? {
        shelf.groups[shelf.group_index(g).ok_or_else(|| format!("There is no group \"{g}\""))?].items.clone()
    } else {
        shelf.iter().cloned().collect()
    };
    if items.is_empty() { Err("There is no preset to export".into()) } else { Ok(items) }
}

fn write(session: &StudioSession, path: &Path, bytes: &[u8], count: usize) -> Result<Value, String> {
    let written = session.io.write(path, bytes)?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": bytes.len(), "count": count}))
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let before = library::sync(session);
    let result = run(session, id, params);
    if let (Err(_), Some(before)) = (&result, before) {
        before.restore(session);
    }
    result
}

/// Runs a command. The library and the flat lists of the session agree already.
fn run(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "presets.list" => list(session, &p),
        "presets.import" => import(session, &p),
        "presets.export" => export(session, &p, params),
        "presets.rename" => {
            let (kind, name) = (kind(&p)?, p.required_str("name")?.trim().to_string());
            if name.is_empty() {
                return Err("The parameter `name` is empty".into());
            }
            let (index, group) = (index(&p)?, text(&p, "group")?);
            let old = change(session, |l| {
                with_shelf!(l, kind, shelf => match (index, group) {
                    (Some(i), _) => {
                        let (g, n) = shelf.locate(i).ok_or_else(|| format!("There is no preset with the index {i}"))?;
                        let item = &mut shelf.groups[g].items[n];
                        let old = item.name().to_string();
                        item.set_name(name.clone());
                        Ok(old)
                    }
                    (None, Some(g)) => {
                        let at = shelf.group_index(g).ok_or_else(|| format!("There is no group \"{g}\""))?;
                        if shelf.group_index(&name).is_some_and(|o| o != at) {
                            return Err(format!("The group \"{name}\" exists already"));
                        }
                        Ok(std::mem::replace(&mut shelf.groups[at].name, name.clone()))
                    }
                    (None, None) => Err("The parameter `index` or `group` is missing".into()),
                })
            })?;
            Ok(json!({"ok": true, "kind": kind, "oldName": old, "name": name}))
        }
        "presets.delete" => {
            let (kind, index, group) = (kind(&p)?, index(&p)?, text(&p, "group")?);
            let (removed, count) = change(session, |l| {
                with_shelf!(l, kind, shelf => {
                    let removed = match (index, group) {
                        (Some(i), _) => vec![shelf.remove(i).ok_or_else(|| format!("There is no preset with the index {i}"))?.name().to_string()],
                        (None, Some(g)) => {
                            let at = shelf.group_index(g).ok_or_else(|| format!("There is no group \"{g}\""))?;
                            shelf.groups.remove(at).items.iter().map(|i| i.name().to_string()).collect()
                        }
                        (None, None) => return Err("The parameter `index` or `group` is missing".into()),
                    };
                    Ok((removed, shelf.len()))
                })
            })?;
            Ok(json!({"ok": true, "kind": kind, "deleted": removed, "count": count}))
        }
        "presets.move" => {
            let kind = kind(&p)?;
            let i = index(&p)?.ok_or("The parameter `index` is missing")?;
            let (to, group) = (p.u32("to", 0, 0..=20_000)? as usize, text(&p, "group")?);
            change(session, |l| with_shelf!(l, kind, shelf => shelf.relocate(i, group, to)))?;
            Ok(json!({"ok": true, "kind": kind, "index": i, "to": to, "group": group}))
        }
        "presets.newGroup" => {
            let (kind, name) = (kind(&p)?, p.required_str("name")?.trim());
            if name.is_empty() {
                return Err("The parameter `name` is empty".into());
            }
            let count = change(session, |l| {
                with_shelf!(l, kind, shelf => {
                    if shelf.group_index(name).is_some() {
                        return Err(format!("The group \"{name}\" exists already"));
                    }
                    shelf.add(name, Vec::new())?;
                    Ok(shelf.groups.len())
                })
            })?;
            Ok(json!({"ok": true, "kind": kind, "name": name, "groups": count}))
        }
        "presets.reset" => {
            let kind = kind(&p)?;
            let base = Library::built_in();
            let count = change(session, |l| {
                match kind {
                    "gradients" => l.gradients = base.gradients.clone(),
                    "patterns" => l.patterns = base.patterns.clone(),
                    _ => l.swatches = base.swatches.clone(),
                }
                Ok(with_shelf!(l, kind, shelf => shelf.len()))
            })?;
            Ok(json!({"ok": true, "kind": kind, "count": count}))
        }
        "presets.addSwatch" => {
            let c = session.foreground;
            let color = SwatchColor::from_rgb8([c.r, c.g, c.b]);
            let name = text(&p, "name")?.map_or_else(|| format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b), str::to_string);
            let group = text(&p, "group")?.unwrap_or(OWN_GROUP);
            let (count, index) = change(session, |l| {
                l.swatches.add(group, vec![Swatch::new(name.clone(), color)])?;
                let g = l.swatches.group_index(group).unwrap_or(0);
                Ok((l.swatches.len(), l.swatches.groups[..=g].iter().map(|g| g.items.len()).sum::<usize>() - 1))
            })?;
            Ok(json!({"ok": true, "count": count, "index": index, "name": name, "group": group}))
        }
        "presets.applyGradient" => apply_gradient(session, &p),
        "presets.fillPattern" => fill_pattern(session, &p),
        "presets.exportAco" => {
            let items = selected(&session.v5.formats.library.swatches, &p)?;
            let path = session.output_path(params, "rattlecraft.aco");
            write(session, &path, &swatches::write_aco(&items)?, items.len())
        }
        "presets.exportGrd" => {
            let items = selected(&session.v5.formats.library.gradients, &p)?;
            let path = session.output_path(params, "rattlecraft.grd");
            write(session, &path, &gradients::write_grd(&items), items.len())
        }
        "presets.exportPat" => {
            let items = selected(&session.v5.formats.library.patterns, &p)?;
            let path = session.output_path(params, "rattlecraft.pat");
            write(session, &path, &patterns::write_pat(&items)?, items.len())
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

fn list(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let (kind, only) = (kind(p)?, text(p, "group")?);
    let lib = &session.v5.formats.library;
    let tools = ToolColors::new(session.foreground, session.background);
    fn groups<T: Named>(shelf: &Shelf<T>, only: Option<&str>, more: impl Fn(&T) -> Value) -> Result<Value, String> {
        if let Some(g) = only {
            shelf.group_index(g).ok_or_else(|| format!("There is no group \"{g}\""))?;
        }
        let mut index = 0;
        let mut out = Vec::new();
        for g in &shelf.groups {
            let first = index;
            index += g.items.len();
            if only.is_some_and(|o| o != g.name) {
                continue;
            }
            let items: Vec<Value> = g
                .items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let mut v = more(item);
                    v["index"] = json!(first + i);
                    v["name"] = json!(item.name());
                    v
                })
                .collect();
            out.push(json!({"name": g.name, "items": items}));
        }
        Ok(json!(out))
    }
    let (count, groups) = match kind {
        "gradients" => (lib.gradients.len(), groups(&lib.gradients, only, |g| json!({"css": g.css(90.0, &tools)}))?),
        "patterns" => (lib.patterns.len(), groups(&lib.patterns, only, |t| json!({"width": t.tile.w, "height": t.tile.h}))?),
        _ => (
            lib.swatches.len(),
            groups(&lib.swatches, only, |s| json!({"color": hex(s.color.to_rgb8()), "value": s.color.describe(), "kind": s.kind}))?,
        ),
    };
    Ok(json!({"ok": true, "kind": kind, "count": count, "groups": groups}))
}

/// The presets of a file, in the order of the file.
pub enum Loaded {
    Swatches(swatches::Palette),
    Gradients(gradients::GradientFile),
    Patterns(patterns::PatternFile),
}

/// Reads a preset file. The content decides about the kind.
pub fn load(name: &str, bytes: &[u8]) -> Result<Loaded, String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if gradients::is_gradient_file(bytes) || matches!(ext.as_str(), "grd" | "ggr") {
        gradients::read(bytes).map(Loaded::Gradients)
    } else if patterns::is_pattern_file(bytes) || ext == "pat" {
        patterns::read(bytes).map(Loaded::Patterns)
    } else {
        swatches::read(name, bytes).map(Loaded::Swatches)
    }
}

fn import(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = p.required_str("path")?;
    let bytes = session.io.read(path)?;
    let file = Path::new(path).file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let stem = Path::new(path).file_stem().map_or_else(|| OWN_GROUP.to_string(), |n| n.to_string_lossy().into_owned());
    let group = text(p, "group")?.unwrap_or(&stem).to_string();
    let ext = file.rsplit_once('.').map_or_else(String::new, |(_, e)| e.to_ascii_lowercase());
    if ext == "shc" {
        return Err("Contour files (SHC) have no public description. This program cannot read them.".into());
    }
    if let Some(result) = styles::import(session, &ext, &bytes, &group) {
        return result;
    }
    if let Some(result) = tones::import(session, &ext, &stem, &bytes) {
        return result;
    }
    let loaded = load(&file, &bytes)?;
    // Presets that have a group in the file keep it.
    fn add<T: Named>(shelf: &mut Shelf<T>, entries: Vec<(String, T)>, group: &str) -> Result<Vec<String>, String> {
        let mut names: Vec<String> = Vec::new();
        for (g, item) in entries {
            let g = if g.is_empty() { group.to_string() } else { g };
            shelf.add(&g, vec![item])?;
            if !names.contains(&g) {
                names.push(g);
            }
        }
        Ok(names)
    }
    let (kind, count, skipped) = match &loaded {
        Loaded::Swatches(f) => (KINDS[0], f.entries.len(), f.skipped),
        Loaded::Gradients(f) => (KINDS[1], f.entries.len(), f.skipped),
        Loaded::Patterns(f) => (KINDS[2], f.entries.len(), f.skipped),
    };
    let groups = change(session, |l| match loaded {
        Loaded::Swatches(f) => add(&mut l.swatches, f.entries, &group),
        Loaded::Gradients(f) => add(&mut l.gradients, f.entries, &group),
        Loaded::Patterns(f) => add(&mut l.patterns, f.entries, &group),
    })?;
    Ok(json!({"ok": true, "kind": kind, "count": count, "skipped": skipped, "groups": groups}))
}

fn export(session: &StudioSession, p: &Params, params: &Value) -> Result<Value, String> {
    let kind = kind(p)?;
    p.str("path")?;
    let path = session.output_path(
        params,
        match kind {
            "gradients" => "gradients.grd",
            "patterns" => "patterns.pat",
            _ => "swatches.ase",
        },
    );
    let ext = path.extension().map_or_else(String::new, |e| e.to_string_lossy().to_ascii_lowercase());
    let title = text(p, "group")?.unwrap_or("RattleCraft");
    let lib = &session.v5.formats.library;
    let one = |n: usize| if n == 1 { Ok(()) } else { Err(format!("A .{ext} file holds one preset. Set the parameter `index`.")) };
    let wrong = || Err(format!("The format \".{ext}\" cannot hold {kind}"));
    let (bytes, count) = match kind {
        "gradients" => {
            let items: Vec<Gradient> = selected(&lib.gradients, p)?;
            let tools = ToolColors::new(session.foreground, session.background);
            let bytes = match ext.as_str() {
                "grd" => gradients::write_grd(&items),
                "ggr" => {
                    one(items.len())?;
                    gradients::write_ggr(&items[0]).into_bytes()
                }
                "svg" => {
                    one(items.len())?;
                    items[0].svg(&tools).into_bytes()
                }
                "css" => css_file(&items, &tools).into_bytes(),
                _ => return wrong(),
            };
            (bytes, items.len())
        }
        "patterns" => {
            let items: Vec<Pattern> = selected(&lib.patterns, p)?;
            let bytes = match (ext.as_str(), p.str_or("patFormat", "photoshop")?) {
                ("pat", "photoshop") => patterns::write_pat(&items)?,
                ("pat", "gimp") => {
                    one(items.len())?;
                    patterns::write_gimp(&items[0])
                }
                ("pat", _) => return Err("`patFormat` must be one of: photoshop, gimp".into()),
                _ => return wrong(),
            };
            (bytes, items.len())
        }
        _ => {
            let items: Vec<Swatch> = selected(&lib.swatches, p)?;
            let colors: Vec<[u8; 3]> = items.iter().map(|s| s.color.to_rgb8()).collect();
            let bytes = match ext.as_str() {
                "aco" => swatches::write_aco(&items)?,
                "act" => swatches::write_act(&colors, None)?,
                "ase" if index(p)?.is_none() && text(p, "group")?.is_none() => {
                    let groups: Vec<(String, Vec<Swatch>)> =
                        lib.swatches.groups.iter().filter(|g| !g.items.is_empty()).map(|g| (g.name.clone(), g.items.clone())).collect();
                    swatches::write_ase(&groups)
                }
                "ase" => swatches::write_ase(&[(text(p, "group")?.unwrap_or("").to_string(), items.clone())]),
                "gpl" => swatches::write_gpl(title, &items),
                "pal" => match p.str_or("palFormat", "jasc")? {
                    "jasc" => swatches::write_jasc(&colors),
                    "riff" => swatches::write_riff(&colors)?,
                    _ => return Err("`palFormat` must be one of: jasc, riff".into()),
                },
                _ => return wrong(),
            };
            (bytes, items.len())
        }
    };
    let mut out = write(session, &path, &bytes, count)?;
    out["kind"] = json!(kind);
    Ok(out)
}

/// A style sheet with one class for each gradient.
fn css_file(items: &[Gradient], tools: &ToolColors) -> String {
    let mut used = std::collections::HashSet::new();
    let mut out = String::new();
    for g in items {
        let mut name: String = g.name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
        name = name.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
        let base = format!("gradient-{}", if name.is_empty() { "preset" } else { &name });
        let mut class = base.clone();
        let mut n = 2;
        while !used.insert(class.clone()) {
            class = format!("{base}-{n}");
            n += 1;
        }
        out.push_str(&format!(".{class} {{\n  background-image: {};\n}}\n", g.css(90.0, tools)));
    }
    out
}

/// Draws `top` over `below`, both with straight alpha.
fn over(below: Rgba8, top: Rgba8) -> Rgba8 {
    if top.a == 255 || below.a == 0 {
        return top;
    }
    let (ta, ba) = (top.a as u32 * 255, below.a as u32 * (255 - top.a as u32));
    let sum = ta + ba;
    if sum == 0 {
        return below;
    }
    let c = |t: u8, b: u8| ((t as u32 * ta + b as u32 * ba + sum / 2) / sum) as u8;
    Rgba8::new(c(top.r, below.r), c(top.g, below.g), c(top.b, below.b), ((sum + 127) / 255) as u8)
}

/// Draws the result of `f` over each pixel.
fn paint(src: &Surface, f: impl Fn(u32, u32) -> Rgba8 + Sync) -> Surface {
    let mut out = src.clone();
    let row = src.w as usize * 4;
    if row > 0 {
        out.data.par_chunks_mut(row).enumerate().for_each(|(y, line)| {
            for (x, c) in line.chunks_exact_mut(4).enumerate() {
                let r = over(Rgba8::new(c[0], c[1], c[2], c[3]), f(x as u32, y as u32));
                c.copy_from_slice(&[r.r, r.g, r.b, r.a]);
            }
        });
    }
    out
}

/// Draws a gradient over a surface. The gradient covers the complete surface, as the
/// "align with layer" option does. The angle 90 runs from the top to the bottom.
pub fn draw_gradient(src: &Surface, g: &Gradient, shape: &str, angle: f32, scale: f32, reverse: bool, opacity: f32, tools: &ToolColors) -> Surface {
    let mut table: Vec<[f32; 4]> = g.table(4096, tools);
    if reverse {
        table.reverse();
    }
    let table: Vec<Rgba8> = table.into_iter().map(|c| pixel([c[0], c[1], c[2], c[3] * opacity])).collect();
    let (s, c) = angle.to_radians().sin_cos();
    let (w, h) = (src.w as f32, src.h as f32);
    // Half of the line that touches the corners of the surface at this angle.
    let half = ((w * c).abs() + (h * s).abs()).max(1.0) / 2.0 * scale;
    paint(src, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - w / 2.0, y as f32 + 0.5 - h / 2.0);
        let (u, v) = (dx * c + dy * s, dy * c - dx * s);
        let t = match shape {
            "radial" => u.hypot(v) / half,
            "angle" => (v.atan2(u) / std::f32::consts::TAU).rem_euclid(1.0),
            "reflected" => (u / half).abs(),
            "diamond" => (u.abs() + v.abs()) / half,
            _ => 0.5 + u / (2.0 * half),
        };
        table[(t.clamp(0.0, 1.0) * 4095.0 + 0.5) as usize]
    })
}

fn apply_gradient(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = p.u32("index", 0, 0..=20_000)? as usize;
    let g = session.v5.formats.library.gradients.get(i).cloned().ok_or_else(|| format!("There is no gradient with the index {i}"))?;
    let shape = p.str_or("shape", "linear")?;
    if !SHAPES.contains(&shape) {
        return Err(format!("`shape` must be one of: {}", SHAPES.join(", ")));
    }
    let (angle, scale) = (p.f32("angle", 90.0, -360.0..=360.0)?, p.f32("scale", 100.0, 1.0..=1000.0)? / 100.0);
    let (reverse, opacity) = (p.bool("reverse", false)?, p.f32("opacity", 100.0, 0.0..=100.0)? / 100.0);
    let tools = ToolColors::new(session.foreground, session.background);
    edit_active(session, &format!("Gradient: {}", g.name), |s| Ok(draw_gradient(s, &g, shape, angle, scale, reverse, opacity, &tools)))?;
    Ok(json!({"ok": true, "index": i, "name": g.name, "shape": shape}))
}

fn fill_pattern(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = p.u32("index", 0, 0..=20_000)? as usize;
    let pattern = session.v5.formats.library.patterns.get(i).cloned().ok_or_else(|| format!("There is no pattern with the index {i}"))?;
    let scale = p.f32("scale", 100.0, 1.0..=1000.0)? / 100.0;
    let opacity = p.f32("opacity", 86.27, 0.0..=100.0)? / 100.0;
    let size = |v: u32| ((v as f32 * scale).round() as u32).clamp(1, 16_384);
    let (w, h) = (size(pattern.tile.w), size(pattern.tile.h));
    if w as u64 * h as u64 > 100_000_000 {
        return Err("The pattern is too large at this scale".into());
    }
    let tile =
        if (w, h) == (pattern.tile.w, pattern.tile.h) { pattern.tile.clone() } else { Arc::new(scale::resize(&pattern.tile, w, h, Kernel::Bicubic)) };
    let layer = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    // The pattern starts at the corner of the document, so that layers with offsets agree.
    let (ox, oy) = (layer.offset_x as i64, layer.offset_y as i64);
    edit_active(session, &format!("Pattern: {}", pattern.name), |s| {
        Ok(paint(s, |x, y| {
            let c = tile.get_pixel((x as i64 + ox).rem_euclid(w as i64) as u32, (y as i64 + oy).rem_euclid(h as i64) as u32);
            Rgba8::new(c.r, c.g, c.b, (c.a as f32 * opacity).round() as u8)
        }))
    })?;
    Ok(json!({"ok": true, "index": i, "name": pattern.name, "tileWidth": w, "tileHeight": h}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 64, 48, Rgba8::white());
        library::sync(&mut s);
        s
    }

    #[test]
    fn a_failed_command_changes_nothing() {
        for (id, params) in [
            ("presets.delete", json!({})),
            ("presets.import", json!({})),
            ("presets.import", json!({"path": "does-not-exist.aco"})),
            ("presets.rename", json!({"name": "x"})),
            ("presets.move", json!({})),
            ("presets.newGroup", json!({})),
            ("presets.applyGradient", json!({"index": 9999})),
            ("presets.fillPattern", json!({"index": 9999})),
            ("presets.exportPat", json!({"index": 9999})),
        ] {
            // The library has more presets than the flat lists of a new session.
            let mut s = StudioSession::new_blank("t", 8, 8, Rgba8::white());
            let lists = |s: &StudioSession| (s.swatches.clone(), s.gradients.len(), s.patterns.len());
            let (old, library) = (lists(&s), s.v5.formats.library.clone());
            assert!(dispatch(&mut s, id, &params).is_err(), "{id}");
            assert_eq!(lists(&s), old, "{id}");
            assert!(Arc::ptr_eq(&s.v5.formats.library, &library), "{id}");
            dispatch(&mut s, "presets.list", &json!({})).unwrap();
            assert!(lists(&s) != old, "a command that succeeds keeps the presets");
        }
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rc-formats-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn each_format_exports_and_imports_through_the_commands() {
        let dir = folder("presets");
        let mut s = session();
        for (kind, file, extra) in [
            ("swatches", "a.aco", json!({})),
            ("swatches", "a.act", json!({"group": "Grays"})),
            ("swatches", "a.ase", json!({})),
            ("swatches", "a.gpl", json!({"group": "Web"})),
            ("swatches", "a.pal", json!({})),
            ("swatches", "b.pal", json!({"palFormat": "riff"})),
            ("gradients", "a.grd", json!({})),
            ("gradients", "a.ggr", json!({"index": 7})),
            ("patterns", "a.pat", json!({})),
            ("patterns", "b.pat", json!({"index": 3, "patFormat": "gimp"})),
        ] {
            let path = dir.join(file).display().to_string();
            let mut q = extra.clone();
            q["kind"] = json!(kind);
            q["path"] = json!(path);
            let out = s.dispatch("presets.export", &q).unwrap();
            let count = out["count"].as_u64().unwrap();
            assert!(count > 0, "{file}");
            let before = s.dispatch("presets.list", &json!({"kind": kind})).unwrap()["count"].as_u64().unwrap();
            let got = s.dispatch("presets.import", &json!({"path": path, "group": "Imported"})).unwrap();
            assert_eq!((got["kind"].as_str(), got["count"].as_u64()), (Some(kind), Some(count)), "{file}");
            let after = s.dispatch("presets.list", &json!({"kind": kind})).unwrap()["count"].as_u64().unwrap();
            assert_eq!(after, before + count);
            s.dispatch("presets.reset", &json!({"kind": kind})).unwrap();
        }
        for file in ["a.svg", "a.css"] {
            let q = json!({"kind": "gradients", "index": 1, "path": dir.join(file).display().to_string()});
            assert!(s.dispatch("presets.export", &q).unwrap()["bytes"].as_u64().unwrap() > 50);
        }
        assert!(s.dispatch("presets.export", &json!({"kind": "patterns", "path": dir.join("x.aco").display().to_string()})).is_err());
        assert!(
            s.dispatch("presets.export", &json!({"kind": "gradients", "path": dir.join("x.ggr").display().to_string()}))
                .unwrap_err()
                .contains("index")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failing_import_does_not_change_the_library() {
        let dir = folder("bad-presets");
        let mut s = session();
        let lib = s.v5.formats.library.clone();
        for (name, bytes) in
            [("x.grd", &b"8BGR\0\x05nothing"[..]), ("x.pat", b"8BPT\0\x01\0\0\0\x01"), ("x.aco", b"\0\x01\0\x09"), ("x.txt", b"hello")]
        {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            assert!(s.dispatch("presets.import", &json!({"path": path.display().to_string()})).is_err(), "{name}");
        }
        assert!(s.dispatch("presets.import", &json!({})).unwrap_err().contains("path"));
        assert!(Arc::ptr_eq(&lib, &s.v5.formats.library));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn library_commands_edit_the_lists_of_the_session() {
        let mut s = session();
        let n = s.swatches.len();
        s.foreground = Rgba8::new(1, 2, 3, 255);
        let out = s.dispatch("presets.addSwatch", &json!({})).unwrap();
        assert_eq!((out["count"].as_u64(), out["name"].as_str()), (Some(n as u64 + 1), Some("#010203")));
        assert_eq!(s.swatches.last().unwrap(), &("#010203".to_string(), Rgba8::new(1, 2, 3, 255)));
        // The color picker adds to the flat list directly.
        s.swatches.push(("Picked <&> \u{1F3A8}".into(), Rgba8::new(9, 9, 9, 255)));
        let out = s.dispatch("presets.list", &json!({"group": OWN_GROUP})).unwrap();
        assert_eq!(out["groups"][0]["items"][1]["name"], "Picked <&> \u{1F3A8}");
        let i = out["groups"][0]["items"][1]["index"].as_u64().unwrap();
        s.dispatch("presets.rename", &json!({"index": i, "name": "New"})).unwrap();
        assert_eq!(s.swatches[i as usize].0, "New");
        s.dispatch("presets.newGroup", &json!({"name": "Mine"})).unwrap();
        s.dispatch("presets.move", &json!({"index": i, "group": "Mine", "to": 0})).unwrap();
        s.dispatch("presets.delete", &json!({"group": "Mine"})).unwrap();
        assert_eq!(s.swatches.len(), n + 1);
        for bad in [json!({}), json!({"index": 99999}), json!({"index": 9999}), json!({"group": "nothing"}), json!({"kind": "brushes", "index": 1})] {
            assert!(s.dispatch("presets.delete", &bad).is_err());
        }
        s.dispatch("presets.reset", &json!({"kind": "swatches"})).unwrap();
        assert_eq!(s.swatches.len(), n);
        assert!(!s.dirty);
    }

    #[test]
    fn gradients_and_patterns_paint_the_active_layer() {
        let mut s = session();
        s.doc.layers.iter_mut().for_each(|l| l.pixels = Surface::new(l.pixels.w, l.pixels.h, Rgba8::transparent()));
        s.dispatch("presets.applyGradient", &json!({"index": 3})).unwrap();
        let l = &s.doc.layers[s.active_layer_idx()].pixels;
        assert!(l.get_pixel(5, 0).r < 8 && l.get_pixel(5, l.h - 1).r > 247);
        assert_eq!(l.get_pixel(0, 9), l.get_pixel(l.w - 1, 9));
        s.dispatch("presets.applyGradient", &json!({"index": 3, "angle": 0, "reverse": true})).unwrap();
        let l = &s.doc.layers[s.active_layer_idx()].pixels;
        assert!(l.get_pixel(0, 5).r > 247 && l.get_pixel(l.w - 1, 5).r < 8);
        for shape in SHAPES {
            s.dispatch("presets.applyGradient", &json!({"index": 60, "shape": shape, "angle": 30})).unwrap();
        }
        s.dispatch("presets.fillPattern", &json!({"index": 5, "opacity": 100})).unwrap();
        let tile = s.v5.formats.library.patterns.get(5).unwrap().tile.clone();
        let l = &s.doc.layers[s.active_layer_idx()].pixels;
        assert_eq!(l.get_pixel(tile.w + 3, 2), tile.get_pixel(3, 2 % tile.h));
        s.dispatch("presets.fillPattern", &json!({"index": 5, "scale": 250})).unwrap();
        let before = s.doc.layers[s.active_layer_idx()].pixels.clone();
        assert!(s.dispatch("presets.fillPattern", &json!({"index": 9999})).is_err());
        assert!(s.dispatch("presets.applyGradient", &json!({"shape": "square"})).is_err());
        assert_eq!(s.doc.layers[s.active_layer_idx()].pixels.data, before.data);
    }
}
