//! Open, new, save and export.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use super::{export, recovery};
use crate::codecs_io::open_document_bytes;
use crate::io_policy::IoPolicy;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio_pro3::default_web_slices;
use crate::studio_pro4::{PrintQueueState, TimelineState};
use crate::studio5::motion::model::Timeline;
use crate::studio5::params::{Params, parse_color};
use crate::studio5::{self, SaveRequest};

/// The file formats of `file.export.exportAs`.
pub const FORMATS: &[&str] = &["png", "jpg", "webp", "bmp", "tga", "tiff", "qoi", "ico", "ppm", "pgm", "pdf", "psd", "rcraft"];

/// True for formats that keep the layers.
fn keeps_layers(ext: &str) -> bool {
    matches!(ext, "rcraft" | "rcrf" | "psd" | "psb")
}

/// Checks that the parameter `scale` agrees with the format of an output file. A file with layers always has the size
/// of the document.
pub fn check_scale(path: &Path, params: &Value) -> Result<(), String> {
    match extension(path) {
        Some(ext) if keeps_layers(&ext) && Params(params).u32("scale", 100, 1..=1600)? != 100 => {
            Err(format!("`scale` works only with flat image formats, not with .{ext}"))
        }
        _ => Ok(()),
    }
}

/// Different names of one format.
fn canonical(ext: &str) -> &str {
    match ext {
        "jpeg" | "jpe" | "jfif" => "jpg",
        "tif" => "tiff",
        "pnm" => "ppm",
        "rcrf" => "rcraft",
        other => other,
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

/// A file name for a document title: without the old extension and without characters that a
/// file system does not permit.
pub fn file_name(title: &str, ext: &str) -> String {
    let stem = match title.rsplit_once('.') {
        Some((stem, end)) if !stem.trim().is_empty() && (1..=6).contains(&end.len()) && end.chars().all(|c| c.is_ascii_alphanumeric()) => stem,
        _ => title,
    };
    let clean: String = stem.chars().take(100).map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_matches('.');
    format!("{}.{ext}", if clean.is_empty() { "Untitled" } else { clean })
}

impl StudioSession {
    /// Replaces the document and removes all state that refers to the previous document.
    /// Application state stays: colors, presets, actions, file limits and tool settings.
    pub fn replace_document(&mut self, doc: Document, title: impl Into<String>, path: Option<PathBuf>) {
        let mut next = Self::new_blank(title, 1, 1, Rgba8::transparent());
        next.timeline = TimelineState::from_doc(&doc);
        next.web_slices = default_web_slices(doc.w.max(1), doc.h.max(1));
        next.doc = doc;
        next.path = path;
        // The areas can still need the folder after they replaced the document.
        next.open_folder = self.open_folder.take();
        next.clipboard = self.clipboard.take();
        next.foreground = self.foreground;
        next.background = self.background;
        next.recording = self.recording;
        next.recorded_actions = std::mem::take(&mut self.recorded_actions);
        next.action_sets = std::mem::take(&mut self.action_sets);
        next.active_action_idx = self.active_action_idx;
        next.action_step_cursor = self.action_step_cursor;
        next.swatches = std::mem::take(&mut self.swatches);
        next.gradients = std::mem::take(&mut self.gradients);
        next.patterns = std::mem::take(&mut self.patterns);
        next.brushes = std::mem::take(&mut self.brushes);
        next.plugins = std::mem::take(&mut self.plugins);
        next.brush_dynamics = self.brush_dynamics.clone();
        next.mixer_reservoir = self.mixer_reservoir;
        next.print_settings = self.print_settings.clone();
        next.copied_style = self.copied_style.take();
        next.lut_preset = std::mem::take(&mut self.lut_preset);
        next.symmetry_mode = self.symmetry_mode;
        next.autosave_path = std::mem::take(&mut self.autosave_path);
        next.shader_code = std::mem::take(&mut self.shader_code);
        next.print_queue = std::mem::replace(&mut self.print_queue, PrintQueueState::new());
        next.pressure_curve = self.pressure_curve;
        next.io = std::mem::take(&mut self.io);
        next.v5 = std::mem::take(&mut self.v5);
        next.v5.on_document_replaced(&next.doc);
        next.art_history_snap = next.composite_output();
        let mut history = std::mem::take(&mut self.history).for_new_document();
        if history.pending.is_some() {
            // The command can still fail. Then the session needs the old pixels again.
            history.replaced_origins.push(std::mem::replace(&mut self.art_history_snap, Surface::blank(1, 1)));
        }
        next.history = history;
        *self = next;
        self.rebase_pending(None);
    }

    /// Opens a file from memory. `name` gives the title and the format hint. When the file is
    /// not valid, the open document stays.
    pub fn open_bytes(&mut self, name: &str, bytes: &[u8], path: Option<PathBuf>) -> Result<(), String> {
        self.open_folder = path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let result = self.transaction("Open", |s| {
            match studio5::open(s, name, bytes) {
                Some(result) => result?,
                None => {
                    let doc = open_document_bytes(bytes, name)?;
                    s.replace_document(doc, name, None);
                }
            }
            s.title = name.to_string();
            s.path = path;
            s.past.clear();
            s.future.clear();
            s.history_labels = vec![format!("Open {name}")];
            studio5::after_open(s, name, bytes);
            s.update_areas();
            studio5::vector::refresh(s);
            s.rebase_pending(None);
            s.mark_clean();
            Ok(())
        });
        self.open_folder = None;
        result
    }

    /// Opens a file through the file policy of the session.
    pub fn open_path(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        let p = self.io.resolve_read(path)?;
        let bytes = self.io.read(&p)?;
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("Opened").to_string();
        self.open_bytes(&name, &bytes, Some(p))
    }

    /// Runs a request of another program with its own file limits. The limits and the automatic
    /// copy of this session stay. Without this, a request can select the file of the next
    /// automatic copy, and the session writes this copy without the limits of the request.
    pub fn with_file_limits<T>(&mut self, io: &IoPolicy, request: impl FnOnce(&mut Self) -> T) -> T {
        let own = std::mem::replace(&mut self.io, io.clone());
        let copy = self.v5.project.recovery_file.take();
        let warnings = Arc::clone(&self.v5.project.open_warnings);
        let result = request(self);
        self.io = own;
        // A new document has a new list of warnings. The copy belongs to the old document and stays.
        let same_document = Arc::ptr_eq(&warnings, &self.v5.project.open_warnings);
        self.v5.project.recovery_file = copy.filter(|_| same_document);
        if !self.dirty {
            // The request saved the document.
            recovery::delete_own(self);
        }
        result
    }

    /// Encodes the document for a file extension. All save and export commands use this
    /// function, so an export has the same pixels as the canvas.
    pub fn encode_document(&self, request: &SaveRequest) -> Result<Vec<u8>, String> {
        let bytes = match studio5::save(self, request) {
            Some(result) => result?,
            None if request.ext == "psd" => crate::psd::encode_psd(&self.doc),
            None => match export::encode_flat(self, request) {
                Some(result) => result?,
                None => return Err(format!("The file extension \".{}\" is not known. Use one of {}.", request.ext, FORMATS.join(", "))),
            },
        };
        studio5::after_encode(self, request, bytes)
    }

    /// The output path of a command: the `path` parameter, or `default_name` in the default
    /// output directory of the file policy.
    pub fn output_path(&self, params: &Value, default_name: &str) -> PathBuf {
        match params.get("path").and_then(|v| v.as_str()) {
            Some(p) => PathBuf::from(p),
            None => self.io.default_output(default_name),
        }
    }

    /// The output path of a command with a saved setting: the `path` parameter, or the setting.
    /// A confined session uses the file name of the setting inside the write root.
    pub fn configured_path(&self, params: &Value, setting: &str) -> PathBuf {
        if let Some(p) = params.get("path").and_then(|v| v.as_str()) {
            return PathBuf::from(p);
        }
        let configured = PathBuf::from(setting);
        match configured.file_name().and_then(|n| n.to_str()) {
            Some(name) if self.io.is_confined() => self.io.default_output(name),
            _ => configured,
        }
    }

    /// Encodes the document and writes it through the file policy. Returns the path and the
    /// number of bytes. This function does not change `path`, `title` and `dirty`.
    pub fn save_path(&self, path: impl AsRef<Path>, params: &Value) -> Result<(PathBuf, usize), String> {
        let p = path.as_ref();
        let ext = extension(p).unwrap_or_else(|| "png".into());
        let options = Params(params);
        let request =
            SaveRequest { ext: &ext, quality: options.u32("quality", 92, 1..=100)? as u8, scale_pct: options.u32("scale", 100, 1..=1600)?, params };
        check_scale(p, params)?;
        self.io.resolve_write(p)?;
        let bytes = self.encode_document(&request)?;
        let written = self.io.write(p, &bytes)?;
        Ok((written, bytes.len()))
    }

    /// True if a file with this extension and these options contains the complete document. Otherwise the file is only a
    /// copy, and the document must stay unsaved.
    pub fn fits_file(&self, ext: &str, params: &Value) -> bool {
        keeps_layers(ext) || (self.is_flat_image() && export::keeps_pixels(self, ext, params))
    }

    /// True when the pixels of one layer are the complete document.
    fn is_flat_image(&self) -> bool {
        let [layer] = self.doc.layers.as_slice() else { return false };
        layer.kind == LayerKind::Raster
            && self.alpha_channels.is_empty()
            && self.paths.is_empty()
            // A mask and a timeline can be off. Then the picture does not show them.
            && !layer.has_mask
            && !self.vector_masks.contains_key(&layer.id)
            && self.v5.motion.timeline == Timeline::None
            && layer.has_pixels
            && (layer.pixels.w, layer.pixels.h) == (self.doc.w, self.doc.h)
            && self.composite_output().data == layer.pixels.data
    }

    /// Saves the document. `None` uses the file of the document. The document then has the new
    /// path and is not `dirty`, if the format can store the complete document. Otherwise the
    /// file is a copy, and the result contains a warning.
    pub fn save_document(&mut self, path: Option<&Path>, params: &Value) -> Result<Value, String> {
        let mut path = match path {
            Some(p) => p.to_path_buf(),
            None => self.path.clone().ok_or("The document has no file yet. Give the parameter `path`.")?,
        };
        if extension(&path).is_none() {
            path.set_extension("rcraft");
        }
        let ext = extension(&path).unwrap_or_default();
        studio5::automate::variables::leave_preview(self);
        let complete = self.fits_file(&ext, params);
        let (written, bytes) = self.save_path(&path, params)?;
        let mut result = json!({"ok": true, "path": written.display().to_string(), "bytes": bytes, "format": canonical(&ext), "complete": complete});
        if complete {
            if let Some(name) = written.file_name().and_then(|n| n.to_str()) {
                self.title = name.to_string();
            }
            self.path = Some(written);
            self.mark_clean();
            recovery::delete_own(self);
        } else {
            result["warning"] = json!(format!(
                "A .{ext} file does not keep all data of the document, so this file is a copy. Save the document as .rcraft to keep all data."
            ));
        }
        Ok(result)
    }
}

pub fn new(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let (w, h) = (p.u32("width", 1280, 1..=MAX_DIM)?, p.u32("height", 720, 1..=MAX_DIM)?);
    let ppi = p.u32("ppi", 72, 1..=9600)?;
    let title = p.str_or("title", "Untitled.rcraft")?.to_string();
    let bg = match p.str("bg") {
        Ok(None | Some("transparent")) => Rgba8::transparent(),
        Ok(Some("white")) => Rgba8::white(),
        Ok(Some("black")) => Rgba8::black(),
        Ok(Some("backgroundColor")) => s.background,
        _ => p.get("bg").and_then(parse_color).ok_or("`bg` must be transparent, white, black, backgroundColor or a color such as \"#336699\"")?,
    };
    let mut doc = Document::new(w, h, bg);
    doc.ppi = ppi as _;
    s.replace_document(doc, title, None);
    studio5::color::tag_new_document(s);
    Ok(json!({"ok": true, "width": w, "height": h, "ppi": ppi, "title": s.title}))
}

fn describe(s: &StudioSession) -> Value {
    json!({
        "ok": true,
        "title": s.title,
        "path": s.path.as_ref().map(|p| p.display().to_string()),
        "width": s.doc.w,
        "height": s.doc.h,
        "layers": s.doc.layers.len(),
        "warnings": *s.v5.project.open_warnings,
    })
}

pub fn open(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    s.open_path(Params(params).required_str("path")?)?;
    Ok(describe(s))
}

pub fn save(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let path = Params(params).str("path")?.map(PathBuf::from);
    s.save_document(path.as_deref(), params)
}

/// Loads the file of the document again. This is a normal undo step.
pub fn revert(s: &mut StudioSession) -> Result<Value, String> {
    let path = s.path.clone().ok_or("The document has no file, so there is no saved state")?;
    let project = s.v5.project.clone();
    s.replace_as_step("Revert", |s| s.open_path(&path))?;
    // The automatic copy still belongs to this document. The next save or autosave needs its name.
    s.v5.project.recovery_file = project.recovery_file;
    s.v5.project.outer_recovery_file = project.outer_recovery_file;
    s.mark_clean();
    Ok(describe(s))
}

pub fn export_as(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let format = p.str("format")?.map(|f| f.trim_start_matches('.').to_ascii_lowercase());
    p.bool("embedProfile", true)?;
    let mut path = p.str("path")?.map(PathBuf::from);
    let given = path.as_deref().and_then(extension);
    let ext = match (format, given) {
        (Some(f), Some(e)) if canonical(&f) != canonical(&e) => {
            return Err(format!("`format` is {f}, but the name of the file ends with .{e}"));
        }
        (_, Some(e)) => e,
        (Some(f), None) => f,
        (None, None) => "png".into(),
    };
    if let Some(p) = &mut path {
        p.set_extension(&ext);
    }
    let path = path.unwrap_or_else(|| s.io.default_output(&file_name(&s.title, &ext)));
    if s.path.as_ref().is_some_and(|own| *own == path) && !s.is_flat_image() && !keeps_layers(&ext) {
        return Err("The export would replace the file of the document. Give another `path`.".into());
    }
    let (written, bytes) = s.save_path(&path, params)?;
    let (w, h) = export::scaled_size(s.doc.w, s.doc.h, p.u32("scale", 100, 1..=1600)?)?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": bytes, "format": canonical(&ext), "width": w, "height": h}))
}

pub fn quick_export(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let mut options = params.as_object().cloned().unwrap_or_default();
    if !options.contains_key("path") {
        options.insert("format".into(), json!("png"));
    }
    export_as(s, &Value::Object(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_does_not_select_the_file_of_the_automatic_copy() {
        let base = std::env::temp_dir().join(format!("rc_file_limits_{}", std::process::id()));
        for name in ["own", "root"] {
            std::fs::create_dir_all(base.join(name)).unwrap();
        }
        let io = IoPolicy::confined(&base.join("root"), &base.join("root")).unwrap();
        let mut s = StudioSession::new_blank("test", 8, 8, Rgba8::white());
        s.autosave_path = base.join("own/autosave.rcraft").display().to_string();
        s.dirty = true;
        // The request writes a copy in its folder. The next copy of the session is in the own folder.
        s.with_file_limits(&io, |s| s.dispatch("file.autosave", &json!({}))).unwrap();
        let first = s.autosave().unwrap();
        assert_eq!(first.parent(), Some(base.join("own").as_path()));
        // The own copy goes away when a request saves the document.
        s.with_file_limits(&io, |s| s.save_document(Some(Path::new("a.rcraft")), &json!({}))).unwrap();
        assert!(!first.exists() && base.join("root/a.rcraft").exists());
        // The copy of a document stays when a request replaces this document.
        s.dirty = true;
        let second = s.autosave().unwrap();
        s.with_file_limits(&io, |s| s.dispatch("file.new", &json!({"width": 4, "height": 4}))).unwrap();
        assert!(second.exists());
        assert!(!s.io.is_confined());
        std::fs::remove_dir_all(base).unwrap();
    }
}
