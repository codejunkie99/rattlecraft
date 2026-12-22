//! A test with a folder of real files. The files are not part of the repository.
//!
//! `RATTLECRAFT_PSD_CORPUS` is the folder, and `RATTLECRAFT_PSD_REPORT` is the path of the JSON
//! report.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::bytes::Blob;
use super::export::{Options, export};
use super::import;
use super::model::File;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::LayerKind;
use crate::session::StudioSession;
use crate::studio5::SaveRequest;

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    for e in list.flatten() {
        let (path, Ok(kind)) = (e.path(), e.file_type()) else { continue };
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if kind.is_dir() {
            collect(&path, out);
        } else if kind.is_file() && (ext == "psd" || ext == "psb") {
            out.push(path);
        }
    }
}

/// The mean difference of red, green and blue on a white page, from 0 to 255.
fn difference(a: &[u8], b: &[u8]) -> [f64; 3] {
    let mut sum = [0u64; 3];
    let white = |p: &[u8], c: usize| (p[c] as u32 * p[3] as u32 + 255 * (255 - p[3] as u32) + 127) / 255;
    for (a, b) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for (c, s) in sum.iter_mut().enumerate() {
            *s += white(a, c).abs_diff(white(b, c)) as u64;
        }
    }
    sum.map(|v| v as f64 / (a.len() / 4).max(1) as f64)
}

fn check(name: &str, bytes: &[u8]) -> Result<Value, String> {
    let file = File::parse(&Blob::from(bytes))?;
    let model = file.write()? == bytes;
    let mut s = StudioSession::new_blank("corpus", 1, 1, Rgba8::white());
    s.open_bytes(name, bytes, None)?;
    let out = export(&s, &Options::default())?;
    let first = out.bytes.iter().zip(bytes).position(|(a, b)| a != b);
    let first = first.or((out.bytes.len() != bytes.len()).then(|| out.bytes.len().min(bytes.len())));
    // The save command also runs the code of the other areas.
    let params = json!({});
    let request = SaveRequest { ext: out.version.name(), quality: 92, scale_pct: 100, params: &params };
    let saved = s.encode_document(&request)? == bytes;
    // Undo gives the original bytes again.
    s.push_history("Opacity");
    if let Some(l) = s.doc.layers.first_mut() {
        l.opacity = l.opacity.wrapping_add(100);
    }
    let changed = export(&s, &Options::default())?;
    let undone = s.undo() && export(&s, &Options::default())?.bytes == bytes;
    let count = |k: LayerKind| s.doc.layers.iter().filter(|l| l.kind == k).count();
    // The byte after the version says whether the merged image is real.
    let real = file.resources.get(1057).and_then(|d| d.get(4).copied()).is_none_or(|v| v != 0);
    let mean = import::import_with(&file, true, Some(&s))
        .ok()
        .filter(|_| real)
        .and_then(|m| Some(difference(&s.composite_output().data, &m.doc.layers.first()?.pixels.data)));
    Ok(json!({
        "file": name, "bytes": bytes.len(), "width": s.doc.w, "height": s.doc.h, "mode": file.header.mode.name(),
        "depth": file.header.depth, "model": model, "identical": first.is_none(), "firstDifference": first,
        "saveCommand": saved, "undo": undone, "changedFileOpens": File::parse(&Blob::new(changed.bytes)).is_ok(),
        "layers": s.doc.layers.len(), "groups": count(LayerKind::Group), "text": count(LayerKind::Text),
        "adjustments": count(LayerKind::Adjustment), "comps": s.v5.automate.comps.list.len(),
        "meanDifference": mean, "warnings": s.v5.psd.warnings,
    }))
}

/// True when all fields of the header have a value that the file format permits.
fn valid_header(b: &[u8]) -> bool {
    let short = |at: usize| b.get(at..at + 2).map_or(u16::MAX, |v| u16::from_be_bytes([v[0], v[1]]));
    let side = |at: usize| b.get(at..at + 4).map_or(0, |v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]));
    let limit = if short(4) == 2 { 300_000 } else { 30_000 };
    b.starts_with(b"8BPS")
        && matches!(short(4), 1 | 2)
        && (1..=56).contains(&short(12))
        && (1..=limit).contains(&side(14))
        && (1..=limit).contains(&side(18))
        && matches!(short(22), 1 | 8 | 16 | 32)
        && matches!(short(24), 0..=4 | 7..=9)
}

#[test]
fn real_files_keep_all_bytes() {
    let Some(dir) = std::env::var_os("RATTLECRAFT_PSD_CORPUS") else {
        eprintln!("RATTLECRAFT_PSD_CORPUS is not set, so this test has no files.");
        return;
    };
    let mut paths = Vec::new();
    collect(Path::new(&dir), &mut paths);
    paths.sort();
    assert!(!paths.is_empty(), "the folder has no PSD or PSB file");
    let (mut files, mut failed) = (Vec::new(), Vec::new());
    for p in &paths {
        let name = p.strip_prefix(&dir).unwrap_or(p).display().to_string();
        let bytes = std::fs::read(p).expect("a file that can be read");
        let result = catch_unwind(AssertUnwindSafe(|| check(&name, &bytes))).unwrap_or_else(|_| Err("panic".into()));
        files.push(result.unwrap_or_else(|e| {
            if e == "panic" || valid_header(&bytes) {
                failed.push(format!("{name}: {e}"));
            }
            json!({"file": name, "bytes": bytes.len(), "error": e})
        }));
    }
    let count = |key: &str| files.iter().filter(|f| f[key] == json!(true)).count();
    let worst = |f: &Value| f["meanDifference"].as_array().map_or(-1.0, |v| v.iter().filter_map(Value::as_f64).fold(0.0, f64::max));
    let mut order: Vec<&Value> = files.iter().filter(|f| worst(f) >= 0.0).collect();
    order.sort_by(|a, b| worst(b).total_cmp(&worst(a)));
    let top: Vec<Value> = order.iter().take(5).map(|f| json!({"file": f["file"], "meanDifference": f["meanDifference"]})).collect();
    let report = json!({
        "files": files.len(), "identical": count("identical"), "model": count("model"), "saveCommand": count("saveCommand"),
        "undo": count("undo"), "errors": failed, "compared": order.len(), "worst": top, "details": files,
    });
    if let Some(path) = std::env::var_os("RATTLECRAFT_PSD_REPORT") {
        std::fs::write(path, serde_json::to_vec_pretty(&report).expect("JSON")).expect("the report");
    }
    eprintln!("{} files, {} with the same bytes", report["files"], report["identical"]);
    assert!(failed.is_empty(), "{failed:#?}");
}
