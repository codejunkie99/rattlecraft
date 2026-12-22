//! Work that takes long and runs beside the window, for example the export of a video or a batch.
//!
//! ```ignore
//! let mut session = jobs::copy(st.session())?;
//! jobs::start(st, "Export coast.mp4", move |progress| {
//!     for (i, file) in files.iter().enumerate() {
//!         if !progress.step(i, files.len()) {
//!             return Err("Cancelled".into());
//!         }
//!         write(&mut session, file)?;
//!     }
//!     Ok("Saved 12 files".to_string())
//! });
//! ```
//!
//! - [`start`] shows the text of the result as a message. [`start_with`] gives the result to a function of the window.
//! - The work runs in its own thread. It must own all its data, so give it a [`copy`] of the session.
//! - [`Progress::step`] tells how much is complete. The result `false` means that the person pressed Cancel. Then the work
//!   stops and returns an error, or it returns what is complete. The error of a cancelled job is not shown.
//! - The status bar shows the progress and the Cancel button.
//! - Without a window (`AppState::headless`: tests and scenes) the work runs at once, before `start` returns.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Duration;

use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::project::history::StateRef;
use rune::{El, Tx, el, row, text};

use crate::app::AppState;
use crate::ui::tokens::*;
use crate::ui::{Ui, measure};

/// The time between two looks at the running jobs.
const WAKE: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Shared {
    done: AtomicUsize,
    total: AtomicUsize,
    cancel: AtomicBool,
}

/// The side of the work: it reports how much is complete.
pub struct Progress(Arc<Shared>);

impl Progress {
    /// `done` of `total` parts are complete. The result is false if the work must stop.
    pub fn step(&self, done: usize, total: usize) -> bool {
        self.0.done.store(done, Ordering::Relaxed);
        self.0.total.store(total, Ordering::Relaxed);
        !self.0.cancel.load(Ordering::Relaxed)
    }
}

struct Job {
    label: String,
    shared: Arc<Shared>,
    /// Takes the result when there is one. The result is true when the job is complete.
    finish: Box<dyn FnMut(&mut AppState) -> bool>,
}

#[derive(Default)]
pub struct Jobs(Vec<Job>);

/// A session with the same document, for work in another thread. It has no history.
pub fn copy(s: &StudioSession) -> Result<StudioSession, String> {
    let mut c = s.session_from_state(StateRef::Step(s.past.len()))?;
    (c.title, c.path) = (s.title.clone(), s.path.clone());
    Ok(c)
}

/// Starts work whose result is a message for the person.
pub fn start(st: &mut AppState, label: impl Into<String>, work: impl FnOnce(&Progress) -> Result<String, String> + Send + 'static) {
    start_with(st, label, work, |st, result| match result {
        Ok(text) => st.info(text),
        Err(e) => st.error(e),
    });
}

/// Starts work. `end` gets the result in the thread of the window, but not after a cancelled job that returns an error.
pub fn start_with<T: Send + 'static>(
    st: &mut AppState,
    label: impl Into<String>,
    work: impl FnOnce(&Progress) -> Result<T, String> + Send + 'static,
    end: impl FnOnce(&mut AppState, Result<T, String>) + 'static,
) {
    let shared = Arc::new(Shared::default());
    let progress = Progress(shared.clone());
    if st.headless || crate::platform::IN_BROWSER {
        let result = work(&progress);
        end(st, result);
        return;
    }
    let label = label.into();
    let (send, receive) = channel();
    std::thread::spawn(move || {
        // The window can be closed before the work ends. Then nobody needs the result.
        let _ = send.send(work(&progress));
    });
    let (name, state) = (label.clone(), shared.clone());
    let mut end = Some(end);
    let finish = move |st: &mut AppState| {
        let result = match receive.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return false,
            // The thread stopped before it sent a result.
            Err(TryRecvError::Disconnected) => Err(format!("{name}: the work stopped because of an internal error.")),
        };
        if result.is_err() && state.cancel.load(Ordering::Relaxed) {
            st.info(format!("{name}: cancelled."));
        } else if let Some(end) = end.take() {
            end(st, result);
        }
        true
    };
    st.jobs.0.push(Job { label, shared, finish: Box::new(finish) });
}

/// Gives the results of complete jobs to their windows. The result is true if the window must be drawn again.
pub fn poll(st: &mut AppState, tx: &mut Tx) -> bool {
    // The pause of a slider can start a job here. This is before the look at the list, because a new job needs the next
    // frame too, and in a browser its result is complete now.
    let started = st.quick_poll(tx);
    if st.jobs.0.is_empty() {
        return started;
    }
    let mut list = std::mem::take(&mut st.jobs.0);
    list.retain_mut(|j| !(j.finish)(st));
    // The end of a job can start the next one.
    list.append(&mut st.jobs.0);
    st.jobs.0 = list;
    if !st.jobs.0.is_empty() {
        tx.wake_after(WAKE);
    }
    true
}

/// The oldest job for the status bar: its name, its progress and the Cancel button.
pub fn line(ui: &Ui) -> Option<El> {
    const BAR: f32 = 120.0;
    let t = ui.t;
    let jobs = &ui.s.jobs.0;
    let job = jobs.first()?;
    let (done, total) = (job.shared.done.load(Ordering::Relaxed), job.shared.total.load(Ordering::Relaxed));
    let stops = job.shared.cancel.load(Ordering::Relaxed);
    let share = if total == 0 { 0.0 } else { (done as f32 / total as f32).min(1.0) };
    let count = match (stops, total) {
        (true, _) => "Stops…".to_string(),
        (_, 0) => "In progress".to_string(),
        _ => format!("{done} of {total}"),
    };
    let mut name = measure::fit(&job.label, 240.0, 11.0, 450.0);
    if jobs.len() > 1 {
        name = format!("{name} and {} more", jobs.len() - 1);
    }
    let mut cancel = row().key("job-cancel").role("button").h(18.0).px(6.0).radius(size::R_FIELD).items_center();
    if !stops {
        cancel = cancel.hover(t.hover).hit().on_press(|st: &mut AppState| {
            if let Some(j) = st.jobs.0.first() {
                j.shared.cancel.store(true, Ordering::Relaxed);
            }
        });
    }
    Some(
        row()
            .key("job")
            .role("status")
            .gap(10.0)
            .items_center()
            .child(text(name).font(TY_SMALL).color(t.text2))
            .child(
                el().size(BAR, 4.0)
                    .radius(2.0)
                    .fill(t.track)
                    .child(el().absolute(0.0, 0.0).size((BAR * share).round(), 4.0).radius(2.0).fill(t.accent)),
            )
            .child(text(count).font(TY_SMALL).color(t.text3))
            .child(cancel.child(text("Cancel").font(TY_SMALL).color(if stops { t.text3 } else { t.text }))),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn with_threads() -> AppState {
        let mut st = AppState::new(true);
        st.headless = false;
        st
    }

    fn wait(st: &mut AppState) {
        let start = Instant::now();
        while !st.jobs.0.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(20), "the job does not end");
            poll(st, &mut Tx::default());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn last_text(st: &AppState) -> String {
        st.toasts.last().map(|t| t.text.clone()).unwrap_or_default()
    }

    #[test]
    fn without_a_window_the_work_is_complete_at_once() {
        let mut st = AppState::new(true);
        start(&mut st, "Work", |p| Ok(format!("ready {}", p.step(1, 1))));
        assert!(st.jobs.0.is_empty());
        assert_eq!(last_text(&st), "ready true");
    }

    #[test]
    fn a_thread_gives_its_result_to_the_window() {
        let mut st = with_threads();
        let mut session = copy(st.session()).unwrap();
        assert_eq!((session.title.clone(), session.doc.layers.len()), (st.session().title.clone(), st.session().doc.layers.len()));
        start_with(
            &mut st,
            "Count",
            move |p| {
                p.step(1, 2);
                session.doc.layers.clear();
                Ok(session.doc.layers.len())
            },
            |st, r| st.info(format!("{r:?}")),
        );
        assert_eq!(st.jobs.0.len(), 1);
        wait(&mut st);
        assert_eq!(last_text(&st), "Ok(0)");
        assert!(!st.session().doc.layers.is_empty(), "the work has its own document");
    }

    #[test]
    fn cancel_stops_the_work_and_shows_no_error() {
        let mut st = with_threads();
        start(&mut st, "Long work", |p| {
            let begin = Instant::now();
            while p.step(0, 10) {
                if begin.elapsed() > Duration::from_secs(10) {
                    return Ok("not cancelled".into());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err("stopped".into())
        });
        st.jobs.0[0].shared.cancel.store(true, Ordering::Relaxed);
        wait(&mut st);
        assert_eq!(last_text(&st), "Long work: cancelled.");
    }
}
