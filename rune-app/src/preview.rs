//! Live preview of a command in a dialog.
//!
//! The first preview keeps the state of the document. Each preview starts again from this state, so the values do not add
//! up. Commit makes one undo step. Cancel brings the kept state back. The session of the engine does this work.
//!
//! While a person moves a slider, [`AppState::quick_preview`] calculates only the visible part with the resolution of the
//! stage, and shows it above the document. The document does not change. After the slider, a job calculates the exact
//! picture. The window does not wait for it.

use std::time::Duration;

use rattlecraft_engine::color_modes::apply_channel_view;
use rattlecraft_engine::geom;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::color::apply_view;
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
    /// The copy that a job makes now: the number of pixels as in `small`, and the token at its start. After Cancel the job
    /// still runs. Its copy has an old state or another document, and only the token shows this.
    asked: Option<(u32, u64)>,
    /// The picture above the document, with the revision that it belongs to and its place: x, y, width, height.
    over: Option<(u64, [u32; 4], Tiles)>,
    /// The values that wait for the exact picture.
    waits: Option<(Instant, String, Value)>,
    /// The newest values, with the revision of the stage and the active layer that all pictures here belong to.
    last: Option<(u64, usize, String, Value)>,
    /// A job calculates an exact picture.
    busy: bool,
    /// The stage shows the exact picture of a job.
    exact: bool,
    /// The fast preview reported an error, so this dialog uses the normal preview.
    failed: bool,
}

/// Gives a copy of a session the settings of the stage: the visible channels, the soft proof, the gamut warning and the
/// exposure. They are not a part of the document, so a copy starts without them.
fn same_view(copy: &mut StudioSession, s: &StudioSession) {
    (copy.channel_vis, copy.solo_channel, copy.gamut_warning) = (s.channel_vis, s.solo_channel, s.gamut_warning);
    (copy.hdr_ev_stops, copy.hdr_aces) = (s.hdr_ev_stops, s.hdr_aces);
    (copy.proof_profile, copy.v5.color.proof) = (s.proof_profile, s.v5.color.proof.clone());
    copy.v5.color.settings = s.v5.color.settings.clone();
}

impl AppState {
    /// Shows the values of a slider without a change of the document. `last` is true at the end of the movement. The result
    /// is false if this is not possible for the command. Then [`AppState::preview`] must do the work.
    pub fn quick_preview(&mut self, id: &str, params: &Value, last: bool) -> bool {
        self.quick_follow();
        if self.quick.failed || !quick::is_quick(self.session(), id, params) {
            return false;
        }
        // Below 100 % one pixel of the stage shows many pixels of the document.
        let step = (1.0 / self.doc_view().zoom.max(0.01)).floor().clamp(1.0, 64.0) as u32;
        if self.quick.small.as_ref().is_none_or(|(s, _)| *s != step) && self.quick.asked.is_none_or(|(s, _)| s != step) {
            // The document goes back to the state before the first preview.
            self.session_mut().begin_preview();
            self.touch();
            let Ok(copy) = jobs::copy(self.session()) else { return false };
            let job = (step, self.quick.token);
            self.quick.asked = Some(job);
            jobs::start_with(
                self,
                "Prepare the preview",
                move |_| SmallCopy::new(copy, step),
                move |st, made| {
                    if st.quick.asked == Some(job) {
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
        self.quick.last = Some((self.revision, self.session().active_layer_idx(), id.to_string(), params.clone()));
        if last {
            self.quick_exact();
        }
        true
    }

    /// The panels and Undo work while the window of the command is open. After a change that did not come from the
    /// preview, the old pictures go away, and the newest values get a new exact picture.
    fn quick_follow(&mut self) {
        let revision = self.revision;
        let Some((_, layer, id, params)) = self.quick.last.take_if(|l| l.0 != revision) else { return };
        self.quick_stop();
        // A command ends the preview of the session. Another active layer does not, but OK uses the layer of the start.
        if !self.preview_active() || self.session().active_layer_idx() != layer {
            self.session_mut().begin_preview();
        }
        self.touch();
        self.quick.waits = Some((Instant::now(), id.clone(), params.clone()));
        self.quick.last = Some((self.revision, self.session().active_layer_idx(), id, params));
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
        same_view(&mut copy, self.session());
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
                    if let Some(l) = &mut st.quick.last {
                        l.0 = st.revision;
                    }
                }
                Err(e) => {
                    // The command cannot give the fast picture, for example because the layer is locked. The normal preview
                    // of the next value shows the reason in the window.
                    st.quick.failed = true;
                    st.quick_stop();
                    st.touch();
                    st.error(e);
                }
            }
        });
    }

    /// Starts the exact picture when a slider does not move any more. The start of each frame calls this function. The
    /// result is true if the work started.
    pub fn quick_poll(&mut self, tx: &mut Tx) -> bool {
        self.quick_follow();
        let Some((at, ..)) = &self.quick.waits else { return false };
        let rest = PAUSE.saturating_sub(at.elapsed());
        if rest.is_zero() && !self.quick.busy {
            self.quick_exact();
            return true;
        }
        tx.wake_after(rest.max(Duration::from_millis(20)));
        false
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

    /// The picture before the open preview. Without a preview: the picture before the last step. It has the channel view and
    /// the soft proof of the stage, so that the compare view shows only the change of the document.
    pub fn picture_before(&self) -> Option<Surface> {
        let s = self.session();
        if let Some(start) = s.preview_start_picture() {
            let mut start = apply_view(s, start);
            apply_channel_view(&mut start, s.color_mode, s.channel_vis, s.solo_channel);
            return Some(start);
        }
        let mut old = s.session_from_state(StateRef::Step(s.past.len().checked_sub(1)?)).ok()?;
        same_view(&mut old, s);
        Some(old.composite_rgba())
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
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::doc::Layer;
    use rattlecraft_engine::studio_pro3::ColorProfile;
    use rattlecraft_engine::studio5::adjust::model::Adjustment;
    use serde_json::json;

    use super::*;

    const GAUSS: &str = "filter.blur.gaussianBlur";

    /// A white layer that is active, below a layer with one color.
    fn below(top: Rgba8) -> StudioSession {
        let mut s = StudioSession::new_blank("Two layers", 64, 64, Rgba8::white());
        s.doc.layers.push(Layer::new_raster(2, b"Top", 64, 64, top));
        s.doc.active_layer = 0;
        s
    }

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
    fn a_job_of_another_document_does_not_give_its_copy() {
        let (red, green) = (Rgba8::new(255, 0, 0, 255), Rgba8::new(0, 255, 0, 255));
        let mut st = AppState::new(true);
        st.add_doc(below(green));
        st.add_doc(below(red));
        st.headless = false;
        let params = json!({ "radius": 2 });
        assert!(st.quick_preview(GAUSS, &params, false));
        // Escape, another tab, and the same window again, before the first job gives its result.
        st.preview_cancel();
        st.activate(st.active - 1);
        assert!(st.quick_preview(GAUSS, &params, false));
        wait(&mut st);
        let (_, mut small) = st.quick.small.take().expect("the copy of the second job");
        let (picture, _) = small.picture(st.session(), GAUSS, &params, geom::Rect { x: 0, y: 0, w: 64, h: 64 }).unwrap();
        assert_eq!(picture.data[..4], [0, 255, 0, 255], "the layer above comes from the active document");
    }

    #[test]
    fn the_exact_picture_has_the_soft_proof_of_the_stage() {
        for command in [false, true] {
            let mut st = AppState::new(true);
            st.select_layer(0);
            if command {
                st.session_mut().dispatch("view.proofColors", &json!({ "enabled": true })).unwrap();
            } else {
                st.session_mut().proof_profile = ColorProfile::AdobeRgb;
            }
            st.touch();
            st.headless = false;
            let params = json!({ "radius": 4 });
            assert!(st.quick_preview(GAUSS, &params, true));
            wait(&mut st);
            assert!(st.override_view.is_some());
            let shown = st.flat().data.clone();
            st.preview_commit(GAUSS, &params).unwrap();
            assert!(st.flat().data == shown, "OK must not change the colors on the stage, command: {command}");
            assert!(st.session().composite_output().data != shown, "the soft proof is visible, command: {command}");
        }
    }

    #[test]
    fn the_preview_follows_a_change_of_the_view_and_of_the_document() {
        let params = json!({ "radius": 2 });
        let exact = |st: &AppState| {
            let mut copy = jobs::copy(st.session()).unwrap();
            same_view(&mut copy, st.session());
            copy.dispatch(GAUSS, &params).unwrap();
            copy.composite_rgba().data
        };
        let mut st = AppState::new(true);
        st.add_doc(below(Rgba8::new(0, 0, 255, 128)));
        st.headless = false;
        assert!(st.quick_preview(GAUSS, &params, true));
        wait(&mut st);
        let mut shown = st.flat().data.clone();
        // The Channels panel, then the Layers panel. The window of the command stays open.
        for step in 0..2 {
            if step == 0 {
                st.session_mut().solo_channel = Some(0);
                st.touch();
            } else {
                st.edit_once("Hide", |s| s.doc.layers[1].flags.visible = false);
            }
            jobs::poll(&mut st, &mut Tx::default());
            wait(&mut st);
            assert!(st.override_view.is_some() && st.flat().data != shown, "step {step}: the stage shows the change");
            shown = st.flat().data.clone();
            assert!(shown == exact(&st), "step {step}: the stage shows what OK makes");
        }
        // Without a change, a frame starts no work.
        assert!(!jobs::poll(&mut st, &mut Tx::default()) && st.quick.waits.is_none());
    }

    #[test]
    fn a_command_that_fails_leaves_no_fast_picture() {
        const LEVELS: &str = "image.adjustments.levels";
        let mut st = AppState::new(true);
        st.add_doc(below(Rgba8::new(0, 0, 255, 128)));
        st.session_mut().doc.layers[0].flags.locked_all = true;
        st.headless = false;
        let params = json!({ "model": Adjustment::new("levels").unwrap().to_json(), "direct": true });
        assert!(st.quick_preview(LEVELS, &params, false));
        // Only the copy, without the exact picture of the first value.
        st.quick.waits = None;
        wait(&mut st);
        assert!(st.quick_preview(LEVELS, &params, true));
        assert!(st.quick.over.is_some(), "the fast picture does not know that the layer is locked");
        wait(&mut st);
        assert!(st.quick.over.is_none() && st.override_view.is_none(), "the stage shows the document again");
        assert!(!st.quick_preview(LEVELS, &params, true), "the normal preview shows the reason");
        assert!(st.preview(LEVELS, &params).unwrap_err().contains("locked"));
    }

    #[test]
    fn the_picture_before_a_step_has_the_view_of_the_stage() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        st.session_mut().solo_channel = Some(1);
        st.session_mut().proof_profile = ColorProfile::AdobeRgb;
        st.touch();
        let start = st.flat().data.clone();
        st.session_mut().dispatch(GAUSS, &json!({ "radius": 6 })).unwrap();
        st.touch();
        assert!(st.flat().data != start);
        assert!(st.picture_before().unwrap().data == start, "before the last step");
        // An open preview starts from the present state.
        let now = st.flat().data.clone();
        st.preview("image.adjustments.invert", &json!({ "direct": true })).unwrap();
        assert!(st.picture_before().unwrap().data == now, "before the preview");
    }

    #[test]
    fn the_frame_that_starts_the_exact_picture_asks_for_the_next_frame() {
        let mut st = AppState::new(true);
        st.add_doc(below(Rgba8::new(0, 0, 255, 128)));
        st.headless = false;
        assert!(st.quick_preview(GAUSS, &json!({ "radius": 2 }), false));
        let (start, mut again) = (Instant::now(), false);
        while st.quick.waits.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20), "the exact picture does not start");
            again = jobs::poll(&mut st, &mut Tx::default());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(again, "without the next frame, the result of the job waits for the next event of the pointer");
        wait(&mut st);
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
