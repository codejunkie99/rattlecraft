//! Live preview of a command in a dialog.
//!
//! The first preview keeps the state of the document. Each preview starts again from this state, so the values do not add
//! up. Commit makes one undo step. Cancel brings the kept state back. The session of the engine does this work.

use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5::project::history::StateRef;
use serde_json::Value;

use crate::app::AppState;

impl AppState {
    pub fn preview_active(&self) -> bool {
        self.session().history.is_previewing()
    }

    /// The picture before the open preview. Without a preview: the picture before the last step.
    pub fn picture_before(&self) -> Option<Surface> {
        let s = self.session();
        s.preview_start_picture().or_else(|| s.state_composite(StateRef::Step(s.past.len().checked_sub(1)?)).ok())
    }

    /// Shows the result of a command on the canvas.
    pub fn preview(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        if !self.preview_active() {
            self.session_mut().begin_preview();
        }
        let result = self.session_mut().preview(id, params);
        self.touch();
        result
    }

    /// Goes back to the kept state, and keeps the current state first if there is no preview yet.
    pub fn preview_reset(&mut self) {
        self.session_mut().begin_preview();
        self.touch();
    }

    pub fn preview_cancel(&mut self) {
        if self.session_mut().cancel_preview() {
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
