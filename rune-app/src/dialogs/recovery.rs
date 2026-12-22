//! The window after a crash: copies of documents that were not saved.
//!
//! The engine writes the copies and gives the list. A copy stays on the disk until the person restores and saves it, or
//! discards it.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::project::recovery::RecoveryFile;
use rune::{El, col, el, row, text};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Button, Ui, icons, measure};

const W: f32 = 520.0;
const ROW: f32 = 48.0;
const LIST: f32 = ROW * 4.0;

pub struct Recovery {
    files: Vec<RecoveryFile>,
    /// The copy that the person must allow to delete.
    asked: Option<PathBuf>,
}

fn lock_path(folder: &Path, process: u32) -> PathBuf {
    folder.join(format!("rattlecraft-{process}.lock"))
}

/// Shows other windows that this process runs. The system releases the lock when the process ends, also after a crash.
pub fn hold_lock(folder: &Path, process: u32) -> Option<File> {
    let lock = File::create(lock_path(folder, process)).ok()?;
    lock.try_lock().ok()?;
    Some(lock)
}

/// Deletes the file of the lock at the normal end of the application.
pub fn remove_lock(folder: &Path) {
    let _ = std::fs::remove_file(lock_path(folder, std::process::id()));
}

/// Another window of the application that still runs has its own copies. The process number is a part of the name.
fn in_use(file: &RecoveryFile) -> bool {
    let name = file.file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let process = name.strip_prefix("rattlecraft-recovery-").and_then(|n| n.split('-').next()).and_then(|n| n.parse::<u32>().ok());
    let Some(p) = process.filter(|_| !file.own) else { return file.own };
    if p == std::process::id() {
        return true;
    }
    // Another program can have the number of a window that crashed, so the lock decides and not the number.
    let lock = file.file.parent().and_then(|dir| File::open(lock_path(dir, p)).ok());
    match lock.map(|l| l.try_lock()) {
        Some(Ok(())) => false,
        Some(Err(TryLockError::WouldBlock)) => true,
        // An earlier version has no lock, and some file systems cannot lock.
        Some(Err(TryLockError::Error(_))) | None => PathBuf::from(format!("/proc/{p}")).exists(),
    }
}

/// Shows the window if there are copies of documents that were not saved.
pub fn offer(st: &mut AppState) {
    let files: Vec<RecoveryFile> = st.session().recovery_files().into_iter().filter(|f| !in_use(f)).collect();
    if !files.is_empty() {
        st.open_dialog(Recovery { files, asked: None });
    }
}

fn age(saved_at: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (n, unit) = match now.saturating_sub(saved_at) {
        0..=59 => return "Less than a minute ago".into(),
        s @ 60..=3599 => (s / 60, "minute"),
        s @ 3600..=86_399 => (s / 3600, "hour"),
        s => (s / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Opens the copy as a new document. The document is not saved yet, so its copy stays on the disk.
fn restore(st: &mut AppState, file: &RecoveryFile) -> bool {
    let mut s = StudioSession::new_blank("Untitled", 1, 1, Rgba8::transparent());
    s.autosave_path = st.session().autosave_path.clone();
    match s.restore_recovery(&file.file) {
        Ok(()) => {
            st.add_doc(s);
            true
        }
        Err(e) => {
            st.error(format!("{} cannot be restored. {e}", file.title));
            false
        }
    }
}

/// Runs `f` for one line. The window closes when the list is empty.
fn with_line(st: &mut AppState, index: usize, f: impl FnOnce(&mut Recovery, &mut AppState, RecoveryFile)) {
    st.with_dialog::<Recovery>(|d, st| {
        if let Some(file) = d.files.get(index).cloned() {
            f(d, st, file);
        }
    });
    if st.dialog_ref::<Recovery>().is_some_and(|d| d.files.is_empty()) {
        st.cancel_dialog();
    }
}

impl Recovery {
    fn line(&self, ui: &Ui, i: usize, f: &RecoveryFile) -> El {
        let t = ui.t;
        let asks = self.asked.as_ref() == Some(&f.file);
        let place = f.original_path.as_ref().map_or_else(|| "Not saved before".to_string(), |p| p.display().to_string());
        let detail = format!("{}  ·  {place}", age(f.saved_at));
        row()
            .key(format!("recovery-{i}"))
            .w(W)
            .h(ROW)
            .gap(10.0)
            .items_center()
            .child(ui.icon(&icons::IMAGE, 16.0, t.text2))
            .child(
                col()
                    .w(W - 26.0 - 190.0)
                    .gap(2.0)
                    .child(text(measure::fit_middle(&f.title, W - 226.0, 12.0, 500.0)).font(TY_MED).color(t.text))
                    .child(ui.hint(measure::fit_middle(&detail, W - 226.0, 11.0, 450.0))),
            )
            .child(ui.btn(format!("recovery-discard-{i}"), if asks { "Delete it?" } else { "Discard" }, Button::Quiet).on_press(
                move |st: &mut AppState| {
                    with_line(st, i, |d, st, file| {
                        if d.asked.as_ref() != Some(&file.file) {
                            d.asked = Some(file.file);
                            return;
                        }
                        d.asked = None;
                        match st.session_mut().discard_recovery(&file.file) {
                            Ok(()) => drop(d.files.remove(i)),
                            Err(e) => st.error(format!("The copy cannot be deleted. {e}")),
                        }
                    });
                },
            ))
            .child(ui.btn(format!("recovery-restore-{i}"), "Restore", Button::Secondary).on_press(move |st: &mut AppState| {
                with_line(st, i, |d, st, file| {
                    if restore(st, &file) {
                        d.files.remove(i);
                    }
                });
            }))
    }
}

impl Dialog for Recovery {
    fn title(&self, _st: &AppState) -> String {
        "Recover documents".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: 40.0 + (self.files.len() as f32 * ROW).min(LIST) }
    }

    fn view(&self, ui: &Ui) -> El {
        let mut list = col().w(W);
        for (i, f) in self.files.iter().enumerate() {
            list = list.child(self.line(ui, i, f));
        }
        let h = (self.files.len() as f32 * ROW).min(LIST);
        el().size(W, 40.0 + h)
            .child(
                ui.paragraph("The application closed before these documents were saved. These are the last automatic copies.".to_string(), W)
                    .absolute(0.0, 0.0),
            )
            .child(col().key("recovery-list").absolute(0.0, 40.0).size(W, h).scroll(scroll()).child(list))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        Some(ui.hint("Cancel keeps the copies for the next start."))
    }

    fn confirm_label(&self) -> &str {
        if self.files.len() > 1 { "Restore all" } else { "Restore" }
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        self.files.retain(|f| !restore(st, f));
        self.files.is_empty()
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("recovery", |st| {
        let line = |title: &str, path: Option<&str>, age: u64| RecoveryFile {
            file: PathBuf::from(format!("/tmp/{title}.rcraft")),
            title: title.into(),
            original_path: path.map(PathBuf::from),
            saved_at: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(age),
            own: false,
        };
        let files = vec![line("Harbor at dawn", Some("/home/person/Pictures/Harbor at dawn.psd"), 340), line("Untitled 2", None, 7300)];
        st.open_dialog(Recovery { files, asked: None });
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_copy(name: &str) -> AppState {
        let dir = super::super::path::sample_folder(name);
        let mut st = AppState::new(true);
        st.session_mut().autosave_path = dir.join("autosave.rcraft").display().to_string();
        for f in st.session().recovery_files() {
            st.session_mut().discard_recovery(&f.file).unwrap();
        }
        let mut lost = StudioSession::new_blank("Lost", 20, 10, Rgba8::white());
        lost.autosave_path = st.session().autosave_path.clone();
        lost.autosave().unwrap();
        let files = st.session().recovery_files();
        assert_eq!(files.len(), 1);
        st.open_dialog(Recovery { files, asked: None });
        st
    }

    #[test]
    fn restore_opens_the_copy_as_a_document_that_is_not_saved() {
        let mut st = with_copy("recovery-restore");
        let count = st.docs.len();
        assert!(st.confirm_dialog());
        assert!(st.dialog.is_none());
        assert_eq!((st.docs.len(), st.doc_size()), (count + 1, [20, 10]));
        assert!(st.session().dirty);
    }

    #[test]
    fn cancel_keeps_the_copies() {
        let mut st = with_copy("recovery-cancel");
        st.cancel_dialog();
        assert_eq!(st.session().recovery_files().len(), 1);
    }

    #[test]
    fn a_copy_is_in_use_while_its_window_holds_the_lock() {
        let dir = super::super::path::sample_folder("recovery-lock");
        // No system gives this number to a process.
        let process = u32::MAX - 5;
        let file = dir.join(format!("rattlecraft-recovery-{process}-1.rcraft"));
        let copy = RecoveryFile { file, title: "Other".into(), original_path: None, saved_at: 0, own: false };
        assert!(!in_use(&copy));
        let lock = hold_lock(&dir, process).unwrap();
        assert!(in_use(&copy));
        drop(lock);
        assert!(!in_use(&copy));
    }

    #[test]
    fn the_copies_of_this_process_are_not_offered() {
        let mut st = with_copy("recovery-own");
        st.cancel_dialog();
        offer(&mut st);
        assert!(st.dialog.is_none());
    }
}
