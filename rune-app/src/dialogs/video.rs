//! The window that writes the timeline to a file: a video, an animated picture, single pictures or the sound.
//!
//! The commands of the engine do the work. The window collects their parameters and shows how large the result is. The
//! export runs as a job ([`crate::jobs`]) with a copy of the document, so a person can continue to work. The status bar
//! shows the progress and the Cancel button.

use std::path::{Path, PathBuf};

use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::motion;
use rattlecraft_engine::studio5::motion::export::run_job;
use rattlecraft_engine::studio5::motion::model::Timeline;
use rattlecraft_engine::studio5::motion::time::{FrameRate, to_seconds};
use rattlecraft_engine::studio5::motion::video::natural_rate;
use rune::{El, TextEdit, Tx, col, el, row};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::jobs::{self, Progress};
use crate::ui::kit::{Button, Ui};
use crate::ui::number::Num;
use crate::ui::tokens::*;

const W: f32 = 560.0;
const H: f32 = 420.0;
/// The column with the controls.
const FIELD_X: f32 = 128.0;
const FIELD_W: f32 = W - FIELD_X;
/// An export with more frames than this needs some time, so the window says it before.
const MANY_FRAMES: i64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Mp4,
    Avi,
    Apng,
    Gif,
    Sequence,
    Wav,
}

impl Format {
    const ALL: [Format; 6] = [Format::Mp4, Format::Avi, Format::Apng, Format::Gif, Format::Sequence, Format::Wav];

    fn name(self) -> &'static str {
        match self {
            Format::Mp4 => "MP4 video",
            Format::Avi => "AVI video",
            Format::Apng => "Animated PNG",
            Format::Gif => "GIF",
            Format::Sequence => "PNG pictures, one for each frame",
            Format::Wav => "WAV, sound only",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Format::Mp4 => "file.export.exportVideo",
            Format::Avi => "file.export.exportAvi",
            Format::Apng => "file.export.exportApng",
            Format::Gif => "file.export.exportGif",
            Format::Sequence => "file.export.exportImageSequence",
            Format::Wav => "file.export.exportAudio",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Avi => "avi",
            Format::Apng | Format::Sequence => "png",
            Format::Gif => "gif",
            Format::Wav => "wav",
        }
    }

    fn note(self) -> &'static str {
        match self {
            Format::Mp4 => "Plays everywhere. The file has no sound: use AVI for sound.",
            Format::Avi => "Large files. Most video editors can read them.",
            Format::Apng => "All colors and transparency. Browsers play it.",
            Format::Gif => "256 colors for each frame. Plays everywhere.",
            Format::Sequence => "The signs #### in the name become the number of the frame.",
            Format::Wav => "All sounds of the timeline in one file.",
        }
    }

    /// The quality at the start, for formats with compression that loses detail.
    fn quality(self) -> Option<f32> {
        match self {
            Format::Mp4 => Some(80.0),
            Format::Avi => Some(90.0),
            _ => None,
        }
    }

    fn has_sound(self) -> bool {
        self == Format::Avi
    }

    /// Each frame of a video has the same length. The other formats keep the length of each frame.
    fn is_constant(self) -> bool {
        matches!(self, Format::Mp4 | Format::Avi)
    }
}

struct Video {
    format: Format,
    /// Percent of the document size.
    scale: f32,
    fps: f32,
    /// The person changed the frame rate. Before that the timeline gives the rate, so that 29.97 stays exact.
    own_rate: bool,
    whole: bool,
    quality: f32,
    sound: bool,
    error: Option<String>,
    /// The file that the person agreed to replace.
    replace: Option<PathBuf>,
}

pub fn open(st: &mut AppState) {
    let m = st.session().v5.motion.synced(st.session());
    let (fps, whole) = match &m.timeline {
        Timeline::None => {
            st.info("The document has no timeline. Create one in the timeline panel.");
            return;
        }
        Timeline::Frames(a) => (natural_rate(a).fps(), true),
        Timeline::Video(v) => (v.rate.fps(), v.work == (0, v.duration)),
    };
    let format = if matches!(m.timeline, Timeline::Frames(_)) { Format::Gif } else { Format::Mp4 };
    let path = start_path(st, format);
    st.panels.timeline.file_name = TextEdit::new(path.display().to_string());
    st.open_dialog(Video {
        format,
        scale: 100.0,
        fps: fps as f32,
        own_rate: false,
        whole,
        quality: format.quality().unwrap_or(90.0),
        sound: !m.audio.is_empty(),
        error: None,
        replace: None,
    });
}

/// The document name in the folder of the document.
fn start_path(st: &AppState, format: Format) -> PathBuf {
    let title = &st.session().title;
    let stem = Path::new(title).file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Animation".into());
    // A title can have signs that a file name must not have.
    let stem: String = stem.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '#') { '-' } else { c }).collect();
    let name = with_format(Path::new(&format!("{stem}.x")), format);
    match st.session().path.as_ref().and_then(|p| p.parent()) {
        Some(folder) => folder.join(name),
        None => st.session().io.default_output(&name.display().to_string()),
    }
}

/// Gives a path the extension of a format, and the place for the frame number if the format needs it.
fn with_format(path: &Path, format: Format) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Animation".into());
    let stem = stem.trim_end_matches('#').trim_end_matches('_').to_string();
    let stem = if format == Format::Sequence { format!("{stem}_####") } else { stem };
    path.with_file_name(format!("{stem}.{}", format.extension()))
}

impl Video {
    fn rate(&self, m: &motion::State) -> FrameRate {
        let own = || FrameRate::from_f64(self.fps as f64).ok();
        match &m.timeline {
            Timeline::Video(v) => if self.own_rate { own() } else { None }.unwrap_or(v.rate),
            Timeline::Frames(a) => if self.own_rate { own() } else { None }.unwrap_or_else(|| natural_rate(a)),
            Timeline::None => FrameRate::default(),
        }
    }

    /// The number of frames that the export writes, and its length in seconds.
    fn amount(&self, m: &motion::State) -> (i64, f64) {
        match &m.timeline {
            Timeline::None => (0, 0.0),
            Timeline::Video(v) => {
                let (from, to) = if self.whole { (0, v.duration) } else { v.work };
                (self.rate(m).frame_count(to - from).max(1), to_seconds(to - from))
            }
            Timeline::Frames(a) if self.own_rate || self.format.is_constant() => {
                (self.rate(m).frame_count(a.duration()).max(1), to_seconds(a.duration()))
            }
            Timeline::Frames(a) => (a.frames.len() as i64, to_seconds(a.duration())),
        }
    }

    fn params(&self, path: &Path) -> Value {
        let mut p = json!({"path": path.display().to_string()});
        if self.format == Format::Wav {
            return p;
        }
        p["scale"] = json!(self.scale);
        p["allFrames"] = json!(self.whole);
        if self.own_rate {
            p["fps"] = json!((self.fps as f64 * 1000.0).round() / 1000.0);
        }
        if self.format.quality().is_some() {
            p["quality"] = json!(self.quality.round() as u32);
        }
        if self.format.has_sound() {
            p["sound"] = json!(self.sound);
        }
        if self.format == Format::Mp4 {
            p["format"] = json!("mp4");
        }
        p
    }

    /// The files that the export replaces: the first one is enough to ask the person.
    fn existing(&self, path: &Path) -> Option<PathBuf> {
        let first = if self.format == Format::Sequence {
            path.with_file_name(path.file_name()?.to_string_lossy().replace("####", "0001"))
        } else {
            path.to_path_buf()
        };
        crate::platform::exists(&first).then_some(first)
    }
}

fn size_text(st: &AppState, scale: f32) -> String {
    let [w, h] = st.doc_size();
    let side = |x: u32| ((x as f64 * scale as f64 / 100.0).round() as u32).max(1);
    format!("{} \u{d7} {} px", side(w), side(h))
}

fn line(ui: &Ui, name: &str, control: El) -> El {
    row().w(W).gap(0.0).child(el().w(FIELD_X).h(size::FIELD_H).child(row().h(size::FIELD_H).items_center().child(ui.label2(name)))).child(control)
}

fn beside(ui: &Ui, control: El, note: impl Into<String>) -> El {
    row().w(FIELD_W).h(size::FIELD_H).gap(10.0).items_center().child(control).child(ui.hint(note))
}

impl Dialog for Video {
    fn title(&self, _st: &AppState) -> String {
        "Render video".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: H }
    }

    fn confirm_label(&self) -> &str {
        if self.replace.is_some() { "Replace" } else { "Export" }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let m = ui.s.session().v5.motion.synced(ui.s.session());
        let is_picture = self.format != Format::Wav;
        let mut out = col().w(W).gap(12.0);

        let names: Vec<String> = Format::ALL.iter().map(|f| f.name().to_string()).collect();
        let current = Format::ALL.iter().position(|f| *f == self.format);
        let format = ui.select_inline("video-format", &names, current, 260.0, |st, i| {
            let format = Format::ALL[i];
            let path = with_format(Path::new(st.panels.timeline.file_name.text.trim()), format);
            st.panels.timeline.file_name = TextEdit::new(path.display().to_string());
            change(st, |d| {
                d.format = format;
                d.quality = format.quality().unwrap_or(d.quality);
            });
        });
        out = out.child(line(ui, "Format", col().gap(6.0).child(format).child(ui.hint(self.format.note()))));

        if is_picture {
            let scale = ui.num_field("video-scale", "", Num::new(self.scale, 1.0, 400.0, "%"), 72.0, |st, x, _| change(st, |d| d.scale = x));
            out = out.child(line(ui, "Size", beside(ui, scale, size_text(ui.s, self.scale))));
            let own = self.own_rate || self.format.is_constant() || matches!(m.timeline, Timeline::Video(_));
            let fps = ui.num_field("video-fps", "", Num::new(self.rate(&m).fps() as f32, 1.0, 120.0, "").step(1.0, 2), 72.0, |st, x, _| {
                change(st, |d| (d.fps, d.own_rate) = (x, true));
            });
            out = out.child(line(
                ui,
                "Frame rate",
                beside(ui, fps, if own { "frames in one second" } else { "Each frame keeps its own duration until you change this." }),
            ));
            let range = match &m.timeline {
                Timeline::Video(_) => {
                    ui.segmented("video-range", &["All", "Work area"], usize::from(!self.whole), 180.0, |st, i| change(st, |d| d.whole = i == 0))
                }
                _ => beside(ui, el(), "All frames"),
            };
            out = out.child(line(ui, "Range", range));
        }
        if self.format.quality().is_some() {
            let quality = ui.num_field("video-quality", "", Num::new(self.quality, 1.0, 100.0, "%"), 72.0, |st, x, _| change(st, |d| d.quality = x));
            out = out.child(line(ui, "Quality", beside(ui, quality, "A higher value makes a larger file.")));
        }
        if self.format.has_sound() {
            let control = if m.audio.is_empty() {
                beside(ui, el(), "The timeline has no sound.")
            } else {
                let on = self.sound;
                let switch = row()
                    .key("video-sound")
                    .role("switch")
                    .hit()
                    .on_press(move |st: &mut AppState| change(st, |d| d.sound = !on))
                    .child(ui.switch(on));
                beside(ui, switch, "Write the sound of the timeline into the file.")
            };
            out = out.child(line(ui, "Sound", control));
        }

        let browse_w = Ui::btn_w("Browse");
        let name =
            row()
                .w(FIELD_W)
                .gap(8.0)
                .items_center()
                .child(ui.input("video-path", &ui.s.panels.timeline.file_name, "File name", FIELD_W - 8.0 - browse_w, |st| {
                    &mut st.panels.timeline.file_name
                }))
                .child(ui.btn("video-browse", "Browse", Button::Secondary).on_press(|st: &mut AppState, tx: &mut Tx| {
                    // The framework has only a window that opens files. A file in the folder is enough to select the folder.
                    st.pick_file(browsed);
                    st.flush(tx);
                }));
        out = out.child(line(ui, "File", name));

        let (frames, seconds) = self.amount(&m);
        let summary = match self.format {
            Format::Wav => format!("{:.2} s of sound", to_seconds(sound_end(&m))),
            _ if frames == 1 => format!("1 frame, {}", size_text(ui.s, self.scale)),
            _ => format!("{frames} frames, {seconds:.2} s, {}", size_text(ui.s, self.scale)),
        };
        out = out.child(ui.hr()).child(ui.text(summary, TY_MED, t.text));
        if let Some(e) = &self.error {
            let (head, color) = if self.replace.is_some() { ("The file exists", t.text) } else { ("The export was not successful", t.danger) };
            out = out.child(col().key("video-error").gap(4.0).child(ui.text(head, TY_MED, color)).child(ui.paragraph(e.clone(), W)));
        } else if is_picture && frames > MANY_FRAMES {
            out = out.child(ui.paragraph("This export can take some minutes. You can continue to work. The status bar shows the progress.", W));
        }
        out
    }

    fn can_confirm(&self, st: &AppState) -> bool {
        !st.panels.timeline.file_name.text.trim().is_empty() && (self.format != Format::Wav || !st.session().v5.motion.audio.is_empty())
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let typed = st.panels.timeline.file_name.text.trim().to_string();
        if typed.is_empty() {
            self.error = Some("Type a file name.".into());
            return false;
        }
        let mut path = PathBuf::from(&typed);
        if path.extension().is_none() || (self.format == Format::Sequence && !typed.contains('#')) {
            path = with_format(&path, self.format);
        }
        if let Some(old) = self.existing(&path)
            && self.replace.as_deref() != Some(old.as_path())
        {
            self.error = Some(format!("Press Replace to write a new file in the place of {}, or type another name.", old.display()));
            self.replace = Some(old);
            return false;
        }
        let session = match jobs::copy(st.session()) {
            Ok(s) => s,
            Err(e) => {
                self.error = Some(e);
                self.replace = None;
                return false;
            }
        };
        let label = format!("Export {}", path.file_name().unwrap_or_default().to_string_lossy());
        let (format, params) = (self.format, self.params(&path));
        jobs::start(st, label, move |p| export(session, format, params, p));
        true
    }
}

/// Writes the file. This function runs in the thread of the job. The result is the message for the person.
fn export(session: StudioSession, format: Format, mut params: Value, progress: &Progress) -> Result<String, String> {
    // The ending of the file is not sufficient: an animated PNG and a PNG sequence have the same one.
    params["command"] = json!(format.command());
    let reply = run_job(session, params, &mut |done, total| progress.step(done, total))?;
    let text = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or_default();
    Ok(if format == Format::Sequence {
        format!("Saved {} files, from {} to {}", reply["files"], text("first"), text("last"))
    } else {
        // For example: an MP4 file has no sound.
        let warning = text("warning");
        format!("Saved {}{}{warning}", text("path"), if warning.is_empty() { "" } else { ". " })
    })
}

/// The end of the last sound. The file with sound has at least the length of the timeline.
fn sound_end(m: &motion::State) -> i64 {
    m.audio.iter().map(|c| c.start + c.duration).max().unwrap_or(0).max(m.duration())
}

/// Changes the settings of the open window. An old message does not fit to new settings.
fn change(st: &mut AppState, f: impl FnOnce(&mut Video)) {
    st.with_dialog::<Video>(|d, _| {
        f(d);
        (d.error, d.replace) = (None, None);
    });
}

/// The person selected a file: the export goes to its folder, and a file with the correct type gives also its name.
fn browsed(st: &mut AppState, picked: PathBuf) {
    let Some(format) = st.dialog_ref::<Video>().map(|d| d.format) else { return };
    let old = PathBuf::from(st.panels.timeline.file_name.text.trim());
    let same_type = picked.extension().is_some_and(|e| e.eq_ignore_ascii_case(format.extension()));
    let path = if same_type && format != Format::Sequence {
        picked
    } else {
        let folder = if crate::platform::is_dir(&picked) { picked } else { picked.parent().map(Path::to_path_buf).unwrap_or_default() };
        folder.join(old.file_name().unwrap_or("Animation".as_ref()))
    };
    st.panels.timeline.file_name = TextEdit::new(path.display().to_string());
    change(st, |_| {});
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    const LIST: &[crate::scenes::Scene] = &[
        ("video", |st| {
            crate::panels::timeline::sample(st);
            open(st);
        }),
        ("video_gif", |st| {
            crate::panels::timeline::sample_frames(st);
            open(st);
        }),
        ("video_error", |st| {
            crate::panels::timeline::sample(st);
            open(st);
            change(st, |d| d.error = Some("Cannot write the file, because the folder is read-only.".into()));
        }),
    ];
    LIST.to_vec()
}

#[cfg(test)]
mod tests {
    use rattlecraft_engine::studio5::motion::export::read_animation;

    use super::*;
    use crate::panels::timeline::sample;

    /// A folder for one test. The name has the process number, so that two runs do not use the same files.
    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rc_video_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn with_file(st: &mut AppState, path: &Path) {
        st.panels.timeline.file_name = TextEdit::new(path.display().to_string());
    }

    fn seconds(pictures: &[(rattlecraft_engine::raster::Surface, i64)]) -> f64 {
        to_seconds(pictures.iter().map(|p| p.1).sum())
    }

    /// The number of frames and of repeats that the control chunk of an animated PNG has. This does not use the engine.
    fn control_chunk(b: &[u8]) -> Option<(u32, u32)> {
        let number = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
        let mut i = 8;
        while let Some(length) = number(i) {
            if b.get(i + 4..i + 8)? == b"acTL" {
                return Some((number(i + 8)?, number(i + 12)?));
            }
            i += 12 + length as usize;
        }
        None
    }

    #[test]
    fn a_document_without_a_timeline_opens_no_window() {
        let mut st = AppState::new(true);
        open(&mut st);
        assert!(st.dialog.is_none());
        assert_eq!(st.visible_toasts().count(), 1);
    }

    #[test]
    fn cancel_changes_nothing() {
        let mut st = AppState::new(true);
        sample(&mut st);
        let steps = st.session().past.len();
        open(&mut st);
        assert!(st.dialog.is_some());
        change(&mut st, |d| (d.format, d.scale) = (Format::Avi, 50.0));
        assert_eq!(st.dialog_ref::<Video>().unwrap().format, Format::Avi);
        st.cancel_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn a_small_animated_png_has_the_size_and_the_length_of_the_window() {
        let dir = folder("apng");
        let mut st = AppState::new(true);
        sample(&mut st);
        open(&mut st);
        change(&mut st, |d| (d.format, d.scale, d.fps, d.own_rate, d.whole) = (Format::Apng, 10.0, 4.0, true, true));
        with_file(&mut st, &dir.join("small.png"));
        let m = st.session().v5.motion.synced(st.session());
        let (frames, _) = st.dialog_ref::<Video>().unwrap().amount(&m);
        let steps = st.session().past.len();
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        let message = st.toasts.last().map(|t| t.text.clone()).unwrap_or_default();
        assert!(message.starts_with("Saved") && message.ends_with("small.png"), "{message}");
        assert_eq!(st.session().past.len(), steps, "an export is not a change of the document");

        let bytes = std::fs::read(dir.join("small.png")).unwrap();
        let (pictures, _) = read_animation(&bytes).unwrap();
        assert_eq!(control_chunk(&bytes).map(|c| c.0 as usize), Some(pictures.len()));
        // The layer moves for two of the five seconds. The file joins the equal frames after that.
        assert_eq!(frames, 20);
        assert!((8..=20).contains(&pictures.len()), "{}", pictures.len());
        assert!((seconds(&pictures) - 5.0).abs() < 0.02, "{}", seconds(&pictures));
        let [w, _] = st.doc_size();
        assert_eq!(pictures[0].0.w, (w as f64 * 0.1).round() as u32);
        assert!(pictures.iter().any(|p| p.0.data != pictures[0].0.data), "the animation moves");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_exists_needs_a_second_press() {
        let dir = folder("replace");
        let file = dir.join("old.gif");
        std::fs::write(&file, b"old").unwrap();
        let mut st = AppState::new(true);
        crate::panels::timeline::sample_frames(&mut st);
        open(&mut st);
        change(&mut st, |d| (d.format, d.scale) = (Format::Gif, 10.0));
        with_file(&mut st, &file);
        st.confirm_dialog();
        assert!(st.dialog_ref::<Video>().is_some_and(|d| d.replace.is_some()));
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert!(std::fs::read(&file).unwrap().starts_with(b"GIF89a"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_error_of_the_export_is_a_message() {
        let dir = folder("error");
        std::fs::write(dir.join("file"), b"x").unwrap();
        let mut st = AppState::new(true);
        sample(&mut st);
        open(&mut st);
        change(&mut st, |d| (d.format, d.scale) = (Format::Apng, 5.0));
        // A file is not a folder, so no system can write below it.
        with_file(&mut st, &dir.join("file").join("a.png"));
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert!(st.toasts.last().is_some_and(|t| t.kind == crate::app::ToastKind::Error));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_export_in_a_thread_writes_the_document_of_its_start() {
        let dir = folder("thread");
        let mut st = AppState::new(true);
        sample(&mut st);
        open(&mut st);
        change(&mut st, |d| (d.format, d.scale, d.fps, d.own_rate, d.whole) = (Format::Apng, 5.0, 2.0, true, true));
        with_file(&mut st, &dir.join("a.png"));
        st.headless = false;
        st.confirm_dialog();
        // The person continues to work. The job has its own copy.
        st.session_mut().doc.layers.clear();
        let begin = std::time::Instant::now();
        while jobs::poll(&mut st, &mut Tx::default()) {
            assert!(begin.elapsed().as_secs() < 60, "the export does not end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (pictures, _) = read_animation(&std::fs::read(dir.join("a.png")).unwrap()).unwrap();
        assert!(pictures.len() > 3 && (seconds(&pictures) - 5.0).abs() < 0.02, "{} {}", pictures.len(), seconds(&pictures));
        assert!(pictures[0].0.data.iter().any(|b| *b != 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_name_follows_the_format() {
        let p = |f| with_format(Path::new("/a/b.c.gif"), f);
        assert_eq!(p(Format::Mp4), Path::new("/a/b.c.mp4"));
        assert_eq!(p(Format::Sequence), Path::new("/a/b.c_####.png"));
        assert_eq!(with_format(Path::new("/a/b_####.png"), Format::Gif), Path::new("/a/b.gif"));
    }
}
