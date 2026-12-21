//! Live preview of a command in a dialog.
//!
//! The first preview saves the document. Each preview starts again from the saved document, so the values do not add up.
//! Commit makes one undo step. Cancel brings the saved document back.

use std::collections::HashMap;

use rattlecraft_engine::doc::Document;
use rattlecraft_engine::text_engine::TypeLayerSpec;
use serde_json::Value;

use crate::app::AppState;

type Step = (String, Document, HashMap<u32, TypeLayerSpec>);

pub struct PreviewBase {
    doc: Document,
    types: HashMap<u32, TypeLayerSpec>,
    past: usize,
    future: Vec<Step>,
    labels: Vec<String>,
    dirty: bool,
}

impl AppState {
    pub fn preview_active(&self) -> bool {
        self.preview_base.is_some()
    }

    /// The document without the preview.
    pub fn preview_document(&self) -> Option<&Document> {
        self.preview_base.as_ref().map(|b| &b.doc)
    }

    /// Shows the result of a command on the canvas.
    pub fn preview(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        self.preview_reset();
        let recording = std::mem::replace(&mut self.session_mut().recording, false);
        let result = self.session_mut().dispatch(id, params);
        self.session_mut().recording = recording;
        self.touch();
        result
    }

    /// Goes back to the saved document, and saves it first if there is no preview yet.
    pub fn preview_reset(&mut self) {
        match self.preview_base.take() {
            Some(base) => {
                self.restore(&base);
                self.preview_base = Some(base);
            }
            None => {
                let s = self.session_mut();
                let base = PreviewBase {
                    doc: s.doc.clone_doc(),
                    types: s.type_specs.clone(),
                    past: s.past.len(),
                    future: s.future.iter().map(|(l, d, t)| (l.clone(), d.clone_doc(), t.clone())).collect(),
                    labels: s.history_labels.clone(),
                    dirty: s.dirty,
                };
                self.preview_base = Some(base);
            }
        }
        self.touch();
    }

    fn restore(&mut self, base: &PreviewBase) {
        let s = self.session_mut();
        s.doc = base.doc.clone_doc();
        s.type_specs = base.types.clone();
        s.past.truncate(base.past);
        s.future = base.future.iter().map(|(l, d, t)| (l.clone(), d.clone_doc(), t.clone())).collect();
        s.history_labels = base.labels.clone();
        s.dirty = base.dirty;
    }

    pub fn preview_cancel(&mut self) {
        if let Some(base) = self.preview_base.take() {
            self.restore(&base);
            self.touch();
        }
    }

    /// Runs the command for the document. The result is one undo step.
    pub fn preview_commit(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        self.preview_cancel();
        let result = self.session_mut().dispatch(id, params);
        self.touch();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn previews_do_not_add_up_and_cancel_restores_the_document() {
        let mut s = AppState::new(true);
        s.select_layer(0);
        let steps = s.session().past.len();
        let original = s.session().doc.layers[0].pixels.data.clone();
        for _ in 0..3 {
            s.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
        }
        assert_ne!(s.session().doc.layers[0].pixels.data, original);
        s.preview_cancel();
        assert_eq!(s.session().doc.layers[0].pixels.data, original);
        assert_eq!(s.session().past.len(), steps);
        s.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
        s.preview_commit("image.adjustments.invert", &json!({"direct": true})).unwrap();
        assert_eq!(s.session().past.len(), steps + 1);
        s.cmd("edit.undo");
        assert_eq!(s.session().doc.layers[0].pixels.data, original);
    }
}
