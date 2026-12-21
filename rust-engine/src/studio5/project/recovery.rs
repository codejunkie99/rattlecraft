//! Automatic copies of the document, and recovery after a crash.
//!
//! A recovery file is a normal project file with one more block, `recovery`. This block has the
//! title and the original path of the document. The file is deleted when the user saves the
//! document.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::project_file::{self, RECOVERY};
use crate::session::StudioSession;
use crate::studio5::Chunk;

const PREFIX: &str = "rattlecraft-recovery-";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
struct Info {
    title: String,
    path: Option<String>,
    saved_at: u64,
}

/// One automatic copy on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryFile {
    pub file: PathBuf,
    /// The title of the document.
    pub title: String,
    /// The file of the document, if the document had one.
    pub original_path: Option<PathBuf>,
    /// Seconds since 1970-01-01.
    pub saved_at: u64,
    /// The copy belongs to the document that is open in this session.
    pub own: bool,
}

impl StudioSession {
    /// The directory of the recovery files.
    pub fn recovery_directory(&self) -> PathBuf {
        let configured = if self.io.is_confined() { self.io.default_output("x") } else { PathBuf::from(&self.autosave_path) };
        configured.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf()
    }

    /// Writes a recovery copy of the document and returns its path. Each session has its own
    /// file. The function does not change the document, `path` and `dirty`.
    pub fn autosave(&mut self) -> Result<PathBuf, String> {
        if self.history.is_previewing() {
            return Err("A preview is open. The document is saved after the preview ends.".into());
        }
        let path = match &self.v5.project.recovery_file {
            Some(p) => p.clone(),
            None => self.new_recovery_path(),
        };
        let (path, _) = self.autosave_to(&path)?;
        self.v5.project.recovery_file = Some(path.clone());
        Ok(path)
    }

    fn new_recovery_path(&self) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = self.recovery_directory();
        let used = self.io.read_dir(&dir).unwrap_or_default();
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("{PREFIX}{}-{n}.rcraft", std::process::id()));
            // A process id can come back after a restart of the computer.
            if !used.iter().any(|u| u.file_name() == path.file_name()) {
                return path;
            }
        }
    }

    fn autosave_to(&self, path: &Path) -> Result<(PathBuf, usize), String> {
        let info = Info {
            title: self.title.clone(),
            path: self.path.as_ref().map(|p| p.display().to_string()),
            saved_at: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        };
        let block = serde_json::to_vec(&info).map_err(|e| format!("Cannot write the recovery data: {e}"))?;
        let bytes = project_file::encode(self, vec![Chunk::new(RECOVERY, block)])?;
        let written = self.io.write(path, &bytes)?;
        Ok((written, bytes.len()))
    }

    /// The recovery files in the recovery directory, newest first. Files that are damaged or
    /// that belong to another program are not in the list.
    pub fn recovery_files(&self) -> Vec<RecoveryFile> {
        let mut found: Vec<RecoveryFile> = self
            .io
            .read_dir(self.recovery_directory())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| is_recovery_name(p))
            .filter_map(|file| {
                let info = read_info(&self.io.read(&file).ok()?)?;
                let own = self.v5.project.recovery_file.as_ref().is_some_and(|p| p.file_name() == file.file_name());
                Some(RecoveryFile { file, title: info.title, original_path: info.path.map(PathBuf::from), saved_at: info.saved_at, own })
            })
            .collect();
        found.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then_with(|| a.file.cmp(&b.file)));
        found
    }

    /// Opens a recovery file. The document gets its old title and path and is `dirty`, because
    /// the original file does not have these changes.
    pub fn restore_recovery(&mut self, file: &Path) -> Result<(), String> {
        let bytes = self.io.read(file)?;
        let info = read_info(&bytes).ok_or("This file is not a recovery file")?;
        self.transaction("Recover", |s| {
            project_file::open(s, &info.title, &bytes)?;
            s.path = info.path.as_ref().map(PathBuf::from);
            s.history_labels = vec![format!("Recover {}", info.title)];
            // The next save deletes only a file with the name of an automatic copy.
            s.v5.project.recovery_file = is_recovery_name(file).then(|| file.to_path_buf());
            s.dirty = true;
            Ok(())
        })
    }

    /// Deletes a recovery file. Other files give an error.
    pub fn discard_recovery(&mut self, file: &Path) -> Result<(), String> {
        let name = file.file_name().ok_or("The path has no file name")?;
        let known = self.recovery_files().into_iter().find(|r| r.file.file_name() == Some(name));
        let known = known.filter(|r| file.parent().is_none_or(|p| p.as_os_str().is_empty() || r.file.parent() == Some(p)));
        let known = known.ok_or("This file is not in the list of recovery files")?;
        self.io.remove_file(&known.file)?;
        if known.own {
            self.v5.project.recovery_file = None;
        }
        Ok(())
    }
}

fn is_recovery_name(file: &Path) -> bool {
    file.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".rcraft"))
}

fn read_info(bytes: &[u8]) -> Option<Info> {
    serde_json::from_slice(&project_file::read_block(bytes, RECOVERY).ok()??).ok()
}

/// Deletes the recovery file of the document after a normal save.
pub(super) fn delete_own(s: &mut StudioSession) {
    if let Some(file) = s.v5.project.recovery_file.take() {
        // The save itself is complete. A file that stays is only offered again later.
        let _ = s.io.remove_file(file);
    }
}

pub fn autosave(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let given = params.get("path").and_then(|v| v.as_str()).map(PathBuf::from);
    let (path, bytes) = match given {
        Some(p) => s.autosave_to(&p)?,
        None => {
            let p = match &s.v5.project.recovery_file {
                Some(p) => p.clone(),
                None => s.new_recovery_path(),
            };
            let written = s.autosave_to(&p)?;
            s.v5.project.recovery_file = Some(written.0.clone());
            written
        }
    };
    Ok(json!({"ok": true, "path": path.display().to_string(), "bytes": bytes}))
}

/// Loads an automatic copy into the open document. This is a normal undo step.
pub fn restore_autosave(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let path = match (params.get("path").and_then(|v| v.as_str()), &s.v5.project.recovery_file) {
        (Some(p), _) => PathBuf::from(p),
        (None, Some(own)) => own.clone(),
        (None, None) => s.configured_path(params, &s.autosave_path),
    };
    let bytes = s.io.read(&path)?;
    let (title, original, own) = (s.title.clone(), s.path.clone(), s.v5.project.recovery_file.clone());
    s.replace_as_step("Restore Autosave", |s| {
        project_file::open(s, &title, &bytes)?;
        s.path = original;
        s.v5.project.recovery_file = own;
        Ok(())
    })?;
    Ok(json!({"ok": true, "path": path.display().to_string(), "w": s.doc.w, "h": s.doc.h, "layers": s.doc.layers.len(), "warnings": *s.v5.project.open_warnings}))
}

pub fn list(s: &StudioSession) -> Value {
    let files: Vec<Value> = s
        .recovery_files()
        .into_iter()
        .map(|r| {
            json!({
                "path": r.file.display().to_string(),
                "title": r.title,
                "originalPath": r.original_path.map(|p| p.display().to_string()),
                "savedAt": r.saved_at,
                "own": r.own,
            })
        })
        .collect();
    json!({"ok": true, "directory": s.recovery_directory().display().to_string(), "count": files.len(), "files": files})
}
