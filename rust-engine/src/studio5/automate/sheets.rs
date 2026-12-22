//! Scripts for many images: contact sheet, picture package, stack and statistics.

use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde_json::{Value, json};

use super::batch::image_list;
use super::images::{draw, load, text};
use super::output::{Conflict, Folder, Named, Target, crop, encode, flat_document, flat_session, folder_param};
use super::player::transaction;
use super::resample::resize;
use super::scope::stem;
use super::text_param;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;
use crate::text_engine::{TextAlign, TypeFont};

/// Name, width and height in millimeters.
pub const PAPERS: &[(&str, f32, f32)] = &[
    ("A4", 210.0, 297.0),
    ("A3", 297.0, 420.0),
    ("A5", 148.0, 210.0),
    ("Letter", 215.9, 279.4),
    ("Legal", 215.9, 355.6),
    ("Tabloid", 279.4, 431.8),
    ("8 x 10 in", 203.2, 254.0),
    ("10 x 15 cm", 100.0, 150.0),
];
pub const PAPER_NAMES: &[&str] = &["A4", "A3", "A5", "Letter", "Legal", "Tabloid", "8 x 10 in", "10 x 15 cm", "custom"];
pub const STATISTICS: &[&str] =
    &["mean", "median", "maximum", "minimum", "range", "sum", "variance", "standardDeviation", "skewness", "kurtosis", "entropy"];

/// Layouts of a picture package: name, and the cells in inches as x, y, width and height on an
/// area of 8 x 10 inches.
type Cell = (f32, f32, f32, f32);
const PACKAGES: &[(&str, &[Cell])] = &[
    ("1 of 8 x 10", &[(0.0, 0.0, 8.0, 10.0)]),
    ("2 of 5 x 7", &[(0.5, 0.0, 7.0, 5.0), (0.5, 5.0, 7.0, 5.0)]),
    ("4 of 4 x 5", &[(0.0, 0.0, 4.0, 5.0), (4.0, 0.0, 4.0, 5.0), (0.0, 5.0, 4.0, 5.0), (4.0, 5.0, 4.0, 5.0)]),
    (
        "8 of 2.5 x 3.5",
        &[
            (0.5, 0.0, 3.5, 2.5),
            (4.0, 0.0, 3.5, 2.5),
            (0.5, 2.5, 3.5, 2.5),
            (4.0, 2.5, 3.5, 2.5),
            (0.5, 5.0, 3.5, 2.5),
            (4.0, 5.0, 3.5, 2.5),
            (0.5, 7.5, 3.5, 2.5),
            (4.0, 7.5, 3.5, 2.5),
        ],
    ),
    (
        "1 of 5 x 7 and 4 of 2.5 x 3.5",
        &[(0.5, 0.0, 7.0, 5.0), (0.5, 5.0, 3.5, 2.5), (4.0, 5.0, 3.5, 2.5), (0.5, 7.5, 3.5, 2.5), (4.0, 7.5, 3.5, 2.5)],
    ),
    (
        "2 of 4 x 5 and 4 of 2.5 x 3.5",
        &[(0.0, 0.0, 4.0, 5.0), (4.0, 0.0, 4.0, 5.0), (0.5, 5.0, 3.5, 2.5), (4.0, 5.0, 3.5, 2.5), (0.5, 7.5, 3.5, 2.5), (4.0, 7.5, 3.5, 2.5)],
    ),
];
pub const PACKAGE_NAMES: &[&str] =
    &["1 of 8 x 10", "2 of 5 x 7", "4 of 4 x 5", "8 of 2.5 x 3.5", "1 of 5 x 7 and 4 of 2.5 x 3.5", "2 of 4 x 5 and 4 of 2.5 x 3.5"];

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Option<Result<Value, String>> {
    Some(match id {
        "file.scripts.contactSheet" => contact_sheet(s, p),
        "file.scripts.picturePackage" => picture_package(s, p),
        "file.scripts.loadFilesIntoStack" => stack(s, p),
        "file.scripts.statistics" => statistics(s, p),
        _ => return None,
    })
}

fn paper(p: &Params) -> Result<(u32, u32, u32), String> {
    let ppi = p.u32("ppi", 150, 10..=1200)?;
    let name = p.str_or("paper", "A4")?;
    let (mut w, mut h) = if name == "custom" {
        (p.u32("width", 1600, 16..=16384)?, p.u32("height", 1200, 16..=16384)?)
    } else {
        let x = PAPERS.iter().find(|x| x.0 == name).ok_or_else(|| format!("`paper` must be one of {}", PAPER_NAMES.join(", ")))?;
        let px = |mm: f32| (mm / 25.4 * ppi as f32).round() as u32;
        (px(x.1), px(x.2))
    };
    if p.bool("landscape", false)? && name != "custom" {
        (w, h) = (h, w);
    }
    if w > 16384 || h > 16384 {
        return Err(format!("The page has {w} x {h} pixels. The largest side is 16384. Use a smaller `ppi`."));
    }
    Ok((w, h, ppi))
}

/// The largest text that fits into a width. A long name gets an ellipsis.
fn caption(name: &str, size: f32, width: u32, color: Rgba8) -> Surface {
    let mut shown = name.to_string();
    loop {
        let px = text(&shown, TypeFont::InterRegular, size, color, TextAlign::Center);
        let n = shown.chars().count();
        if px.w <= width || n <= 4 {
            return px;
        }
        let keep = ((n as f32 * width as f32 / px.w as f32) as usize).clamp(3, n - 1);
        shown = format!("{}…", shown.trim_end_matches('…').chars().take(keep.saturating_sub(1)).collect::<String>());
    }
}

/// Shows a new document as one undo step, so the user can return to the old document. The new
/// document has no file, so a save does not write over the file of the old document.
fn show(s: &mut StudioSession, step: &str, doc: Document, title: impl Into<String>) {
    let mut new = StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    new.replace_document(doc, title, None);
    s.push_history(step);
    macro_rules! take {
        ($($field:ident),+ $(,)?) => { $(std::mem::swap(&mut s.$field, &mut new.$field);)+ };
    }
    take!(
        doc,
        path,
        title,
        type_specs,
        color_mode,
        bit_depth,
        hdr_ev_stops,
        hdr_aces,
        hdr_buffers,
        indexed_palette,
        channel_vis,
        solo_channel,
        smart_objects,
        paths,
        active_path_idx,
        variables,
        data_sets,
        active_data_set,
        art_history_snap,
        ext_styles,
        vector_masks,
        alpha_channels,
        web_slices,
        timeline,
        scene_3d,
    );
    s.v5.restore_from(&new.v5);
}

fn contact_sheet(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let files = image_list(s, p)?;
    if files.is_empty() {
        return Err("The folder has no image".into());
    }
    let (w, h, ppi) = paper(p)?;
    let columns = p.u32("columns", 4, 1..=100)?;
    let rows = p.u32("rows", 5, 1..=100)?;
    let mm = |v: f32| (v / 25.4 * ppi as f32).round() as u32;
    let margin = mm(p.f32("margin", 10.0, 0.0..=200.0)?);
    let gap = mm(p.f32("gap", 4.0, 0.0..=100.0)?);
    let captions = p.bool("captions", true)?;
    let extension = p.bool("showExtension", false)?;
    let points = p.f32("fontSize", 8.0, 2.0..=72.0)?;
    let size = points / 72.0 * ppi as f32;
    let rotate = p.bool("rotate", false)?;
    let across = p.bool("across", true)?;
    let (paper_color, ink) = (p.color("background", Rgba8::white())?, p.color("textColor", Rgba8::new(40, 40, 40, 255))?);
    let title = if captions { (size * 1.6).ceil() as u32 } else { 0 };
    let room = |side: u32, n: u32| side.checked_sub(margin * 2 + gap * (n - 1)).map(|v| v / n).unwrap_or(0);
    let (cw, ch) = (room(w, columns), room(h, rows));
    if cw < 8 || ch < title + 8 {
        return Err("The cells are too small. Use fewer rows or columns, a smaller margin, or a larger page.".into());
    }
    let each = (columns * rows) as usize;
    let pages = files.len().div_ceil(each);
    let page = p.u32("page", 1, 1..=pages as u32)? as usize;
    let dir = text_param(p, "outputDir")?.map(PathBuf::from);
    let mut warnings: Vec<Value> = Vec::new();
    let draw_page = |s: &StudioSession, n: usize, warnings: &mut Vec<Value>| {
        let mut sheet = Surface::new(w, h, paper_color);
        for (i, f) in files.iter().skip((n - 1) * each).take(each).enumerate() {
            let i = i as u32;
            let (c, r) = if across { (i % columns, i / columns) } else { (i / rows, i % rows) };
            let (x, y) = (margin + c * (cw + gap), margin + r * (ch + gap));
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match load(s, f) {
                Err(e) => warnings.push(json!({"file": f.display().to_string(), "message": e})),
                Ok(px) => {
                    let room = (cw, ch - title);
                    let turn = rotate && (px.w > px.h) != (room.0 > room.1) && px.w != px.h;
                    let px = if turn { super::images::rotate(&px, 90.0) } else { px };
                    let k = (room.0 as f64 / px.w as f64).min(room.1 as f64 / px.h as f64);
                    let side = |v: u32| ((v as f64 * k).round() as u32).max(1);
                    let px = resize(&px, side(px.w), side(px.h));
                    draw(&mut sheet, &px, (x + (room.0.saturating_sub(px.w)) / 2) as i32, (y + (room.1.saturating_sub(px.h)) / 2) as i32);
                }
            }
            if captions {
                let label = caption(if extension { &name } else { stem(&name) }, size, cw, ink);
                draw(&mut sheet, &label, (x + cw.saturating_sub(label.w) / 2) as i32, (y + ch - title / 2) as i32 - label.h as i32 / 2);
            }
        }
        sheet
    };
    if let Some(dir) = dir {
        let target = Target::read(&Params(&json!({"format": p.str_or("format", "jpg")?, "quality": p.u32("quality", 90, 1..=100)?})), "jpg")?;
        let mut folder = Folder::new(&s.io, &dir, Conflict::read(p)?)?;
        let mut written = Vec::new();
        for n in 1..=pages {
            let sheet = draw_page(s, n, &mut warnings);
            let mut one = flat_session(s, sheet);
            one.doc.ppi = ppi;
            let out = encode(&mut one, &target)?;
            match folder.name(&format!("contact-sheet-{n:03}"), &target.ext) {
                Named::Write(path) => written.push(json!(s.io.write(path, &out.bytes)?.display().to_string())),
                Named::Skip(path) => warnings.push(json!({"file": path.display().to_string(), "message": "The file exists"})),
            }
        }
        return Ok(json!({"ok": true, "pages": pages, "files": written, "images": files.len(), "width": w, "height": h, "warnings": warnings}));
    }
    let sheet = draw_page(s, page, &mut warnings);
    show(s, "Contact Sheet", flat_document(sheet, ppi, "Contact Sheet"), format!("Contact Sheet {page:03}"));
    Ok(
        json!({"ok": true, "pages": pages, "page": page, "images": files.len(), "width": w, "height": h, "cellWidth": cw, "cellHeight": ch - title, "warnings": warnings}),
    )
}

/// Puts one picture several times on a page for a print shop.
fn picture_package(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let ppi = p.u32("ppi", 300, 36..=1200)?;
    let name = p.str_or("layout", PACKAGE_NAMES[1])?;
    let cells = PACKAGES.iter().find(|x| x.0 == name).ok_or_else(|| format!("`layout` must be one of {}", PACKAGE_NAMES.join(", ")))?.1;
    let fill = match p.str_or("mode", "fill")? {
        "fill" => true,
        "fit" => false,
        _ => return Err("`mode` must be fill or fit".into()),
    };
    let label = text_param(p, "label")?.map(String::from);
    let source = match text_param(p, "path")? {
        Some(f) => load(s, Path::new(f)).map_err(|e| format!("Cannot use {f}: {e}"))?,
        None => s.composite_output(),
    };
    let px = |inch: f32| (inch * ppi as f32).round() as u32;
    let mut page = Surface::new(px(8.0), px(10.0), p.color("background", Rgba8::white())?);
    for (x, y, w, h) in cells {
        let (w, h) = (px(*w), px(*h));
        // The picture turns when it fits better that way.
        let turned = (source.w > source.h) != (w > h) && source.w != source.h;
        let pic = if turned { super::images::rotate(&source, 90.0) } else { source.clone_surface() };
        let (kx, ky) = (w as f64 / pic.w as f64, h as f64 / pic.h as f64);
        let k = if fill { kx.max(ky) } else { kx.min(ky) };
        let side = |v: u32| ((v as f64 * k).round() as u32).clamp(1, 16384);
        let mut pic = resize(&pic, side(pic.w), side(pic.h));
        if fill {
            pic = crop(&pic, pic.w.saturating_sub(w) / 2, pic.h.saturating_sub(h) / 2, w, h);
        }
        let (ox, oy) = (px(*x) + w.saturating_sub(pic.w) / 2, px(*y) + h.saturating_sub(pic.h) / 2);
        draw(&mut page, &pic, ox as i32, oy as i32);
        if let Some(l) = &label {
            let t = caption(l, ppi as f32 * 0.11, w, Rgba8::white());
            let t = super::images::with_shadow(&t, 2);
            draw(&mut page, &t, (px(*x) + w.saturating_sub(t.w) / 2) as i32, (px(*y) + h) as i32 - t.h as i32 - px(0.03) as i32);
        }
    }
    let (w, h) = (page.w, page.h);
    show(s, "Picture Package", flat_document(page, ppi, "Picture Package"), "Picture Package");
    Ok(json!({"ok": true, "layout": name, "pictures": cells.len(), "width": w, "height": h, "ppi": ppi}))
}

/// The first of these commands that exists aligns the layers.
const ALIGN: &[&str] = &["edit.autoAlignLayers", "photo.autoAlign", "image.autoAlign"];

fn stack(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let files = image_list(s, p)?;
    if files.is_empty() {
        return Err("The list has no image".into());
    }
    if files.len() > 500 {
        return Err(format!("The stack has {} files. The limit is 500.", files.len()));
    }
    let (align, smart) = (p.bool("align", false)?, p.bool("smartObject", false)?);
    let mut warnings: Vec<Value> = Vec::new();
    let mut layers = Vec::new();
    let mut bytes = 0u64;
    for f in &files {
        match load(s, f) {
            Ok(px) => {
                bytes += px.data.len() as u64;
                if bytes > 4 << 30 {
                    return Err("The images of the stack need more than 4 GB of memory".into());
                }
                layers.push((f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), px));
            }
            Err(e) => warnings.push(json!({"file": f.display().to_string(), "message": e})),
        }
    }
    let (Some(w), Some(h)) = (layers.iter().map(|l| l.1.w).max(), layers.iter().map(|l| l.1.h).max()) else {
        return Err("No file of the list is an image".into());
    };
    let mut doc = Document::new(w, h, Rgba8::transparent());
    doc.layers.clear();
    // The first file is the top layer, as in the file list.
    for (name, px) in layers.into_iter().rev() {
        let mut full = Surface::new(w, h, Rgba8::transparent());
        draw(&mut full, &px, (w - px.w) as i32 / 2, (h - px.h) as i32 / 2);
        let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
        l.pixels = full;
        doc.add_layer(l);
    }
    let count = doc.layers.len();
    show(s, "Load Files into Stack", doc, "Stack");
    if align {
        match ALIGN.iter().find(|id| super::expr::command_exists(id)) {
            Some(id) => {
                if let Err(e) = s.dispatch(id, &json!({})) {
                    warnings.push(json!({"message": format!("The layers are not aligned: {e}")}));
                }
            }
            None => warnings.push(json!({"message": "The layers are not aligned, because this version has no command for it"})),
        }
    }
    if smart {
        // The smart object holds the stack as one picture.
        let result = transaction(s, "Convert to Smart Object", |s| {
            if s.doc.layers.len() > 1 {
                s.dispatch("layer.flattenImage", &json!({}))?;
            }
            s.dispatch("layer.smartObjects.convertToSmartObject", &json!({}))
        });
        match result {
            Ok(_) => warnings.push(json!({"message": "The smart object has the flat image of the stack"})),
            Err(e) => warnings.push(json!({"message": format!("No smart object: {e}")})),
        }
    }
    Ok(json!({"ok": true, "layers": count, "width": w, "height": h, "warnings": warnings}))
}

/// One statistic of a list of values from 0 to 255.
fn statistic(mode: usize, v: &mut [u8]) -> f64 {
    let n = v.len() as f64;
    let mean = v.iter().map(|x| *x as f64).sum::<f64>() / n;
    let moment = |k: i32| v.iter().map(|x| (*x as f64 - mean).powi(k)).sum::<f64>() / n;
    match mode {
        0 => mean,
        1 => {
            v.sort_unstable();
            let m = v.len() / 2;
            if v.len() % 2 == 1 { v[m] as f64 } else { (v[m - 1] as f64 + v[m] as f64) / 2.0 }
        }
        2 => v.iter().copied().max().unwrap_or(0) as f64,
        3 => v.iter().copied().min().unwrap_or(0) as f64,
        4 => (v.iter().copied().max().unwrap_or(0) - v.iter().copied().min().unwrap_or(0)) as f64,
        5 => mean * n,
        6 => moment(2) / 255.0,
        7 => moment(2).sqrt(),
        // The two shape values are around 0, so the result has its middle at 128.
        8 => {
            let d = moment(2);
            if d < 1e-9 { 128.0 } else { 128.0 + 32.0 * moment(3) / d.powf(1.5) }
        }
        9 => {
            let d = moment(2);
            if d < 1e-9 { 128.0 } else { 128.0 + 32.0 * (moment(4) / (d * d) - 3.0) }
        }
        // Entropy in bits. 8 bits give 255.
        _ => {
            v.sort_unstable();
            let mut sum = 0.0;
            for run in v.chunk_by(|a, b| a == b) {
                let q = run.len() as f64 / n;
                sum -= q * q.log2();
            }
            sum * 255.0 / 8.0
        }
    }
}

fn statistics(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let name = p.str_or("statistic", "median")?;
    let mode = STATISTICS.iter().position(|m| *m == name).ok_or_else(|| format!("`statistic` must be one of {}", STATISTICS.join(", ")))?;
    let mut warnings: Vec<Value> = Vec::new();
    let from_files = p.has("files") || text_param(p, "input")?.is_some();
    let mut images: Vec<Surface> = Vec::new();
    if from_files {
        for f in image_list(s, p)? {
            match load(s, &f) {
                Ok(px) => images.push(px),
                Err(e) => warnings.push(json!({"file": f.display().to_string(), "message": e})),
            }
            if images.iter().map(|i| i.data.len() as u64).sum::<u64>() > 4 << 30 {
                return Err("The images need more than 4 GB of memory".into());
            }
        }
    } else {
        for l in s.doc.layers.iter().filter(|l| l.has_pixels && l.flags.visible) {
            let mut px = Surface::new(s.doc.w, s.doc.h, Rgba8::transparent());
            draw(&mut px, &l.pixels, l.offset_x, l.offset_y);
            images.push(px);
        }
    }
    if images.len() < 2 {
        return Err("Statistics need at least two images. Give `input`, `files` or a document with two visible pixel layers.".into());
    }
    let (w, h) = (images.iter().map(|i| i.w).max().unwrap_or(1), images.iter().map(|i| i.h).max().unwrap_or(1));
    let images: Vec<Surface> = images
        .into_iter()
        .map(|px| {
            if (px.w, px.h) == (w, h) {
                return px;
            }
            let mut full = Surface::new(w, h, Rgba8::transparent());
            draw(&mut full, &px, (w - px.w) as i32 / 2, (h - px.h) as i32 / 2);
            full
        })
        .collect();
    let mut out = Surface::new(w, h, Rgba8::transparent());
    let stride = w as usize * 4;
    out.data.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
        let mut values: Vec<u8> = Vec::with_capacity(images.len());
        for x in 0..w as usize {
            let at = y * stride + x * 4;
            // A transparent pixel is not a value. The images can have different sizes.
            let used = images.iter().filter(|i| i.data[at + 3] > 0).count();
            if used == 0 {
                continue;
            }
            for c in 0..3 {
                values.clear();
                values.extend(images.iter().filter(|i| i.data[at + 3] > 0).map(|i| i.data[at + c]));
                row[x * 4 + c] = statistic(mode, &mut values).round().clamp(0.0, 255.0) as u8;
            }
            row[x * 4 + 3] = 255;
        }
    });
    let count = images.len();
    let title = format!("Statistics {name}");
    if from_files {
        show(s, "Statistics", flat_document(out, 72, &title), title);
    } else {
        let mut l = Layer::new_raster(0, title.as_bytes(), 1, 1, Rgba8::transparent());
        l.pixels = out;
        s.push_history("Statistics");
        s.doc.add_layer(l);
    }
    s.dirty = true;
    Ok(json!({"ok": true, "statistic": name, "images": count, "width": w, "height": h, "warnings": warnings}))
}

/// The folder for the pages of a contact sheet, for the dialog.
pub fn default_folder(s: &StudioSession) -> Result<PathBuf, String> {
    folder_param(s, &Params(&Value::Null), "outputDir", "contact-sheets")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics_have_known_values() {
        let v = [10u8, 20, 30, 40];
        let f = |name: &str| statistic(STATISTICS.iter().position(|m| *m == name).unwrap(), &mut v.to_vec());
        assert_eq!((f("mean"), f("median"), f("maximum"), f("minimum"), f("range"), f("sum")), (25.0, 25.0, 40.0, 10.0, 30.0, 100.0));
        assert!((f("standardDeviation") - 125f64.sqrt()).abs() < 1e-9);
        assert!((f("variance") - 125.0 / 255.0).abs() < 1e-9);
        assert_eq!(f("skewness"), 128.0, "a symmetric list");
        assert!((f("entropy") - 2.0 * 255.0 / 8.0).abs() < 1e-9, "four different values have two bits");
        assert_eq!(statistic(9, &mut [7, 7, 7]), 128.0);
    }

    #[test]
    fn each_package_is_inside_the_page_and_has_no_overlap() {
        assert_eq!(PACKAGES.iter().map(|p| p.0).collect::<Vec<_>>(), PACKAGE_NAMES);
        for (name, cells) in PACKAGES {
            for (i, a) in cells.iter().enumerate() {
                assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= 8.0 && a.1 + a.3 <= 10.0, "{name}");
                for b in &cells[i + 1..] {
                    assert!(a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1, "{name}");
                }
            }
        }
    }
}
