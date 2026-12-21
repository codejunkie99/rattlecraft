//! Live preview of a command in a dialog.
//!
//! The first preview keeps the state of the document. Each preview starts again from this state, so the values do not add
//! up. Commit makes one undo step. Cancel brings the kept state back. The session of the engine does this work.
//!
//! While a person moves a slider, [`AppState::quick_preview`] calculates only the visible part with the resolution of the
//! stage, and shows it above the document. The document does not change. After the slider, a job calculates the exact
//! picture. The window does not wait for it.

use std::time::Duration;

use rattlecraft_engine::geom;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5::filters::quick::{self, Quick as SmallCopy};
use rattlecraft_engine::studio5::project::history::StateRef;
use rune::Tx;
use rune::time::Instant;
use serde_json::Value;

use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::jobs;
use crate::render::Tiles;

/// A slider that stays for this time gets the exact picture.
const PAUSE: Duration = Duration::from_millis(250);

/// The fast preview of a slider.
#[derive(Default)]
pub struct Quick {
    /// Grows with each new value, so that the result of old work is not shown.
    token: u64,
    /// The copy of the document, and how many pixels of the document one of its pixels shows.
    small: Option<(u32, SmallCopy)>,
    /// The copy that a job makes now.
    asked: Option<u32>,
    /// The picture above the document, with the revision that it belongs to and its place: x, y, width, height.
    over: Option<(u64, [u32; 4], Tiles)>,
    /// The values that wait for the exact picture.
    waits: Option<(Instant, String, Value)>,
    /// A job calculates an exact picture.
    busy: bool,
    /// The stage shows the exact picture of a job.
    exact: bool,
    /// The fast preview reported an error, so this dialog uses the normal preview.
    failed: bool,
}

impl AppState {
    /// Shows the values of a slider without a change of the document. `last` is true at the end of the movement. The result
    /// is false if this is not possible for the command. Then [`AppState::preview`] must do the work.
    pub fn quick_preview(&mut self, id: &str, params: &Value, last: bool) -> bool {
        if self.quick.failed || !quick::is_quick(self.session(), id, params) {
            return false;
        }
        // Below 100 % one pixel of the stage shows many pixels of the document.
        let step = (1.0 / self.doc_view().zoom.max(0.01)).floor().clamp(1.0, 64.0) as u32;
        if self.quick.small.as_ref().is_none_or(|(s, _)| *s != step) && self.quick.asked != Some(step) {
            // The document goes back to the state before the first preview.
            self.session_mut().begin_preview();
            self.touch();
            let Ok(copy) = jobs::copy(self.session()) else { return false };
            self.quick.asked = Some(step);
            jobs::start_with(
                self,
                "Prepare the preview",
                move |_| SmallCopy::new(copy, step),
                move |st, made| {
                    if st.quick.asked == Some(step) {
                        st.quick.asked = None;
                        st.quick.failed = made.is_err();
                        st.quick.small = made.ok().map(|c| (step, c));
                    }
                },
            );
        }
        self.quick.token += 1;
        self.quick.waits = Some((Instant::now(), id.to_string(), params.clone()));
        if let Some((step, mut small)) = self.quick.small.take() {
            let size = self.doc_size();
            let shown = self.xform().visible(self.stage_size(), size).map(|p| p.map(|v| v.max(0) as u32));
            let picture =
                shown.map(|[x0, y0, x1, y1]| small.picture(self.session(), id, params, geom::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }));
            self.quick.small = Some((step, small));
            match picture {
                Some(Ok((s, at))) => {
                    let tiles = Tiles::of_part(&s, [at.x, at.y], step, size);
                    self.quick.over = Some((self.revision, [at.x, at.y, at.w, at.h], tiles));
                }
                // The normal preview shows the reason.
                Some(Err(_)) => {
                    self.quick.failed = true;
                    return false;
                }
                None => {}
            }
        }
        if last {
            self.quick_exact();
        }
        true
    }

    /// Calculates the exact picture of the newest values beside the window.
    pub fn quick_exact(&mut self) {
        if self.quick.busy {
            return;
        }
        let Some((_, id, params)) = self.quick.waits.take() else { return };
        let Ok(mut copy) = jobs::copy(self.session()) else { return };
        self.quick.busy = true;
        let token = self.quick.token;
        let s = self.session();
        (copy.channel_vis, copy.solo_channel, copy.gamut_warning) = (s.channel_vis, s.solo_channel, s.gamut_warning);
        // The error of the command is a part of the result. A job that ends with an error after Cancel would not call the
        // function below, and `busy` would stay.
        let work =
            move |_: &jobs::Progress| -> Result<Result<Surface, String>, String> { Ok(copy.dispatch(&id, &params).map(|_| copy.composite_rgba())) };
        jobs::start_with(self, "Preview", work, move |st, result| {
            st.quick.busy = false;
            // The person changed the value again, or closed the window.
            if st.quick.token != token {
                return;
            }
            match result.and_then(|r| r) {
                Ok(s) => {
                    st.override_view = Some(s);
                    (st.quick.exact, st.quick.over) = (true, None);
                    st.touch();
                }
                Err(e) => st.error(e),
            }
        });
    }

    /// Starts the exact picture when a slider does not move any more. The start of each frame calls this function.
    pub fn quick_poll(&mut self, tx: &mut Tx) {
        let Some((at, ..)) = &self.quick.waits else { return };
        let rest = PAUSE.saturating_sub(at.elapsed());
        if rest.is_zero() && !self.quick.busy {
            self.quick_exact();
        } else {
            tx.wake_after(rest.max(Duration::from_millis(20)));
        }
    }

    /// Removes the fast preview. The results of jobs that run are not shown.
    fn quick_stop(&mut self) {
        if self.quick.exact {
            self.override_view = None;
        }
        self.quick = Quick { token: self.quick.token + 1, busy: self.quick.busy, failed: self.quick.failed, ..Quick::default() };
    }

    /// The picture of the fast preview, if it covers the visible part of the document.
    pub fn quick_tiles(&self, xf: &ViewXform, stage: [f32; 2]) -> Option<Tiles> {
        let (revision, [x, y, w, h], tiles) = self.quick.over.as_ref()?;
        let [x0, y0, x1, y1] = xf.visible(stage, tiles.size)?.map(|v| v.max(0) as u32);
        (*revision == self.revision && *x <= x0 && *y <= y0 && x + w >= x1 && y + h >= y1).then(|| tiles.clone())
    }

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
        self.quick_stop();
        if !self.preview_active() {
            self.session_mut().begin_preview();
        }
        let result = self.session_mut().preview(id, params);
        self.touch();
        result
    }

    /// Goes back to the kept state, and keeps the current state first if there is no preview yet.
    pub fn preview_reset(&mut self) {
        self.quick_stop();
        self.session_mut().begin_preview();
        self.touch();
    }

    pub fn preview_cancel(&mut self) {
        self.quick_stop();
        self.quick.failed = false;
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
    use serde_json::json;

    use super::*;

    const GAUSS: &str = "filter.blur.gaussianBlur";

    /// Runs the jobs and the timer until nothing is left, as the frames of the window do it.
    fn wait(st: &mut AppState) {
        let start = Instant::now();
        while st.quick.busy || st.quick.asked.is_some() || st.quick.waits.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "the job does not end");
            jobs::poll(st, &mut Tx::default());
            st.quick_poll(&mut Tx::default());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_slider_shows_a_fast_picture_and_then_the_exact_one() {
        let radius = |r: u32| json!({ "radius": r });
        let layers = |st: &AppState| st.session().doc.layers.iter().map(|l| l.pixels.data.clone()).collect::<Vec<_>>();
        let mut st = AppState::new(true);
        st.headless = false;
        st.select_layer(0);
        let (start, steps) = (layers(&st), st.session().past.len());
        // The first value makes the small copy. After the pause the exact picture comes, also without the end of the drag.
        assert!(st.quick_preview(GAUSS, &radius(3), false));
        wait(&mut st);
        assert!(st.override_view.is_some());
        assert!(st.quick_preview(GAUSS, &radius(6), false));
        let (xf, stage) = (st.xform(), st.stage_size());
        assert!(st.quick_tiles(&xf, stage).is_some(), "the fast picture covers the stage");
        assert!(st.quick_preview(GAUSS, &radius(9), true));
        wait(&mut st);
        let mut copy = jobs::copy(st.session()).unwrap();
        copy.dispatch(GAUSS, &radius(9)).unwrap();
        assert!(st.flat().data == copy.composite_rgba().data, "the exact picture of the newest value");
        assert!(layers(&st) == start && st.session().past.len() == steps, "a preview does not change the document");

        st.preview_cancel();
        assert!(st.override_view.is_none() && st.quick_tiles(&xf, stage).is_none() && layers(&st) == start);

        // OK comes before the end of the job. The old result must not come back.
        assert!(st.quick_preview(GAUSS, &radius(4), true));
        st.preview_commit(GAUSS, &radius(4)).unwrap();
        assert_eq!(st.session().past.len(), steps + 1);
        wait(&mut st);
        assert!(st.override_view.is_none() && layers(&st) != start);
    }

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
