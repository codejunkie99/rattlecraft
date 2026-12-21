//! The question before a changed document closes.

use rune::{El, col, el, row, text};

use super::path::{save_then, stem};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::ui::tokens::*;
use crate::ui::{Button, Ui, icons, measure};

struct Close;

/// Closes the active document. A document with changes asks first.
pub fn ask(st: &mut AppState) {
    if st.home {
        return;
    }
    if st.session().dirty {
        st.open_dialog(Close);
    } else {
        close_without_saving(st);
    }
}

/// The tab shows the contents of a smart object. The outer document is behind them and can have changes that are not saved.
fn shows_contents(st: &AppState) -> bool {
    st.session().v5.smart.edit.is_some()
}

fn close_without_saving(st: &mut AppState) {
    if shows_contents(st) {
        // Only the contents close. The tab shows the outer document again.
        while st.cancel_dialog() {}
        st.cmd("layer.smartObjects.cancelContents");
    } else {
        st.close_doc(st.active);
    }
}

const W: f32 = 420.0;

impl Dialog for Close {
    fn title(&self, st: &AppState) -> String {
        format!("Save {}?", measure::fit_middle(&stem(&st.session().title), W - 120.0, 13.0, 600.0))
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: 52.0 }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let steps = ui.s.session().past.len();
        let detail = match steps {
            0 => "The document has changes that are not saved.".to_string(),
            1 => "One change is not saved yet.".to_string(),
            n => format!("The document has changes that are not saved. The history has {n} steps."),
        };
        el().size(W, 52.0).child(
            row()
                .absolute(0.0, 4.0)
                .w(W)
                .gap(12.0)
                .child(ui.icon(&icons::WARNING, 20.0, t.text2))
                .child(col().gap(4.0).child(text(detail).font(TY).color(t.text)).child(ui.hint("If you do not save, these changes are lost."))),
        )
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        Some(ui.btn("close-discard", "Don't save", Button::Quiet).on_press(close_without_saving))
    }

    fn confirm_label(&self) -> &str {
        "Save"
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if shows_contents(st) {
            // After an error the contents and the question stay open.
            return st.cmd("layer.smartObjects.commitContents");
        }
        // A document without a file opens the window for a name. The document closes when the file is written.
        // The dialog of the system answers later. The question is still open then.
        save_then(
            st,
            Some(Box::new(|st| {
                if st.dialog_ref::<Close>().is_some() {
                    st.cancel_dialog();
                }
                st.close_doc(st.active);
            })),
        );
        // After a failed save the question stays, so that no work is lost.
        st.dialog.is_some() || st.home || !st.session().dirty
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("close-document", |st| {
        st.edit_once("Opacity", |s| s.doc.layers[0].opacity = 200);
        ask(st);
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::path;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::session::StudioSession;

    fn two_documents(changed: bool) -> AppState {
        let mut st = AppState::new(true);
        let mut s = StudioSession::new_blank("Second", 20, 10, Rgba8::white());
        s.dirty = false;
        st.add_doc(s);
        if changed {
            st.edit_once("Opacity", |s| s.doc.layers[0].opacity = 80);
        }
        st
    }

    #[test]
    fn a_clean_document_closes_at_once() {
        let mut st = two_documents(false);
        ask(&mut st);
        assert_eq!(st.docs.len(), 1);
        assert!(st.dialog.is_none());
    }

    #[test]
    fn cancel_keeps_the_document_and_dont_save_closes_it() {
        let mut st = two_documents(true);
        ask(&mut st);
        assert_eq!((st.docs.len(), st.dialog.is_some()), (2, true));
        st.cancel_dialog();
        assert_eq!((st.docs.len(), st.session().dirty, st.session().doc.layers[0].opacity), (2, true, 80));
        ask(&mut st);
        close_without_saving(&mut st);
        assert_eq!((st.docs.len(), st.dialog.is_some()), (1, false));
    }

    #[test]
    fn the_contents_of_a_smart_object_close_before_their_document() {
        let mut st = two_documents(true);
        assert!(st.apply("layer.smartObjects.convertToSmartObject", &serde_json::json!({})).is_some());
        assert!(st.apply("layer.smartObjects.editContents", &serde_json::json!({})).is_some());
        assert!(shows_contents(&st));
        ask(&mut st);
        assert_eq!((st.docs.len(), shows_contents(&st), st.session().dirty), (2, false, true));
        // Save writes the contents into the outer document.
        assert!(st.apply("layer.smartObjects.editContents", &serde_json::json!({})).is_some());
        st.edit_once("Opacity", |s| s.doc.layers[0].opacity = 90);
        ask(&mut st);
        st.confirm_dialog();
        assert_eq!((st.docs.len(), shows_contents(&st), st.dialog.is_some()), (2, false, false));
        ask(&mut st);
        assert!(st.dialog.is_some(), "the outer document asks");
    }

    #[test]
    fn save_writes_the_file_and_then_closes_the_document() {
        let dir = path::sample_folder("close");
        let mut st = two_documents(true);
        let file = dir.join("Second.rcraft");
        st.session_mut().path = Some(file.clone());
        ask(&mut st);
        st.confirm_dialog();
        assert!(file.is_file());
        assert_eq!((st.docs.len(), st.dialog.is_some()), (1, false));
    }

    #[test]
    fn a_new_document_gets_a_name_before_it_closes() {
        let dir = path::sample_folder("close-new");
        let mut st = two_documents(true);
        st.settings.folder = Some(dir.display().to_string());
        ask(&mut st);
        st.confirm_dialog();
        assert!(st.dialog_ref::<path::Files>().is_some());
        assert_eq!(st.docs.len(), 2);
        st.confirm_dialog();
        assert!(dir.join("Second.rcraft").is_file());
        assert_eq!((st.docs.len(), st.dialog.is_some()), (1, false));
    }

    #[test]
    fn a_failed_save_keeps_the_document_open() {
        let mut st = two_documents(true);
        st.session_mut().path = Some("/no/such/device/\0/x.rcraft".into());
        ask(&mut st);
        st.confirm_dialog();
        assert_eq!(st.docs.len(), 2);
        assert!(st.dialog.is_some() && st.session().dirty);
    }
}
