//! The start screen: new document, open a file, sample picture and recent files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rune::{El, Tx, col, el, row, text};

use crate::app::AppState;
use crate::dialogs::preferences::short_folder;
use crate::geometry::Rect;
use crate::render;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

const W: f32 = 640.0;
const ROW: f32 = 48.0;
const ROWS: usize = 8;
/// Size of the small pictures in the list.
const PICTURE: [f32; 2] = [48.0, 36.0];
/// A larger file has no picture in the list, because it takes too long to read.
const LARGEST_FILE: u64 = 40_000_000;

/// The small picture of a file.
#[derive(Clone)]
enum Small {
    /// Another thread reads the file now.
    Reads,
    /// The file has no picture, or the file does not exist.
    None,
    Ready([u32; 2], Vec<u8>),
}

static PICTURES: LazyLock<Mutex<HashMap<PathBuf, Small>>> = LazyLock::new(Mutex::default);

fn keep(path: &Path, s: Small) {
    if let Ok(mut all) = PICTURES.lock() {
        all.insert(path.to_path_buf(), s);
    }
}

fn read_picture(path: &Path) -> Small {
    let small_enough = crate::platform::size(path).is_some_and(|n| n <= LARGEST_FILE);
    let mut s = StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    if !small_enough || s.open_path(path).is_err() {
        return Small::None;
    }
    let doc = [s.doc.w.max(1), s.doc.h.max(1)];
    // Two pixels for each point, for screens with a high resolution.
    let k = (PICTURE[0] * 2.0 / doc[0] as f32).min(PICTURE[1] * 2.0 / doc[1] as f32);
    let (size, data) = render::thumbnail(&s.composite_output(), [0, 0], doc, doc.map(|v| ((v as f32 * k).round() as u32).max(2)));
    Small::Ready(size, data)
}

/// The picture of a recent file. Another thread reads the file, so the window does not wait for a large document.
fn picture(ui: &Ui, path: &Path) -> Small {
    if let Some(s) = PICTURES.lock().ok().and_then(|all| all.get(path).cloned()) {
        return s;
    }
    if ui.s.headless {
        let s = read_picture(path);
        keep(path, s.clone());
        return s;
    }
    keep(path, Small::Reads);
    let path = path.to_path_buf();
    crate::platform::spawn(move || {
        // A damaged file must not leave the row in the state "reads".
        let s = std::panic::catch_unwind(|| read_picture(&path)).unwrap_or(Small::None);
        keep(&path, s);
    });
    Small::Reads
}

fn open_recent(st: &mut AppState, path: &Path) {
    if crate::platform::exists(path) {
        // The picture can be different after the person works on the file.
        if let Ok(mut all) = PICTURES.lock() {
            all.remove(path);
        }
        st.open_file(path);
    } else {
        st.recent.retain(|p| p != path);
        crate::prefs::save(st);
        st.error("This file does not exist any more. It is removed from the list.");
    }
}

fn file_row(ui: &Ui, i: usize, path: &Path) -> El {
    let t = ui.t;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let folder = path.parent().map(short_folder).unwrap_or_default();
    let exists = crate::platform::exists(path);
    let frame = row().size(PICTURE[0], PICTURE[1]).center();
    let image = match picture(ui, path) {
        Small::Ready(size, data) => {
            let k = (PICTURE[0] / size[0].max(1) as f32).min(PICTURE[1] / size[1].max(1) as f32);
            let (w, h) = ((size[0] as f32 * k).round().max(2.0), (size[1] as f32 * k).round().max(2.0));
            frame.child(ui.thumb(&render::to_pixels((size, data)), w, h))
        }
        _ => frame.radius(3.0).fill(t.control).child(ui.icon(&icons::IMAGE, 16.0, t.text3)),
    };
    let (to_open, to_forget) = (path.to_path_buf(), path.to_path_buf());
    let help = if exists { path.display().to_string() } else { "This file does not exist any more.".to_string() };
    row()
        .w(W)
        .h(ROW)
        .items_center()
        .child(
            row()
                .key(format!("recent-{i}"))
                .role("button")
                .w(W - 32.0)
                .h(ROW)
                .px(8.0)
                .gap(12.0)
                .radius(size::R_BUTTON)
                .items_center()
                .hover(t.hover)
                .hit()
                .help(help)
                .on_press(move |st: &mut AppState| open_recent(st, &to_open))
                .child(image)
                .child(
                    col()
                        .gap(3.0)
                        .child(text(measure::fit_middle(&name, W - 140.0, 12.0, 500.0)).font(TY_MED).color(if exists { t.text } else { t.text3 }))
                        .child(text(measure::fit_middle(&folder, W - 140.0, 11.0, 450.0)).font(TY_SMALL).color(t.text3)),
                ),
        )
        .child(el().size(8.0, 1.0))
        .child(ui.icon_btn_sm(format!("recent-forget-{i}"), &icons::CLOSE, "Remove from the list", Look::Idle).on_press(move |st: &mut AppState| {
            st.recent.retain(|p| *p != to_forget);
            crate::prefs::save(st);
        }))
}

/// The keys that help most on this screen.
fn tips(ui: &Ui) -> El {
    let t = ui.t;
    let mut line = row().w(W).h(20.0).gap(24.0).items_center();
    for (id, name) in [("file.new", "New document"), ("file.open", "Open a file"), ("edit.search", "Search all commands")] {
        let Some(keys) = crate::keymap::shortcut(id) else { continue };
        line = line
            .child(row().gap(6.0).items_center().child(text(keys).font(TY_SMALL_MED).color(t.text2)).child(text(name).font(TY_SMALL).color(t.text3)));
    }
    line
}

pub fn view(ui: &Ui, area: Rect) -> El {
    let t = ui.t;
    // The list uses the free height, so that the tips are always visible.
    let top = (area.h * 0.14).round().clamp(24.0, 140.0);
    let rows = (((area.h - top - 240.0) / ROW).floor().max(1.0) as usize).min(ROWS);
    let recent: Vec<&PathBuf> = ui.s.recent.iter().take(rows).collect();
    let mut list = col().w(W);
    if recent.is_empty() {
        list = list.child(ui.hint("Files that you open or save are listed here."));
    }
    for (i, p) in recent.into_iter().enumerate() {
        list = list.child(file_row(ui, i, p));
    }
    let buttons = row()
        .gap(8.0)
        .child(ui.btn("home-new", "New document", Button::Primary).on_press(|st: &mut AppState| {
            st.cmd("file.new");
        }))
        .child(ui.btn("home-open", "Open…", Button::Secondary).on_press(|st: &mut AppState, tx: &mut Tx| {
            st.cmd_tx("file.open", tx);
        }))
        .child(
            ui.btn("home-sample", "Open sample picture", Button::Quiet).on_press(|st: &mut AppState| st.add_doc(StudioSession::new_showcase_doc())),
        );
    let column = col()
        .absolute(((area.w - W) * 0.5).round(), top)
        .w(W)
        .child(row().h(28.0).items_center().child(text("RattleCraft").font(TY_HEAD).color(t.text)))
        .child(row().h(24.0).items_center().child(ui.hint("Photo editor")))
        .child(ui.gap(16.0))
        .child(buttons)
        .child(ui.gap(32.0))
        .child(ui.section("Recent files"))
        .child(list)
        .child(ui.gap(24.0))
        .child(tips(ui));
    el().key("home").absolute(area.x, area.y).size(area.w, area.h).fill(t.stage).child(column)
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("home-empty", |st| {
            st.home = true;
            st.recent.clear();
        }),
        ("home-recent", |st| {
            let dir = crate::dialogs::path::sample_folder("home");
            st.home = true;
            st.recent = ["Harbor at night.png", "Meadow.png", "Old town.png", "Removed file.psd"].iter().map(|n| dir.join(n)).collect();
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_does_not_exist_leaves_the_list() {
        let dir = crate::dialogs::path::sample_folder("home-test");
        let mut st = AppState::new(true);
        st.home = true;
        let (gone, here) = (dir.join("gone.png"), dir.join("Meadow.png"));
        st.recent = vec![gone.clone(), here.clone()];
        open_recent(&mut st, &gone);
        assert!(st.home && !st.recent.contains(&gone));
        open_recent(&mut st, &here);
        assert!(!st.home);
        assert_eq!([st.session().doc.w, st.session().doc.h], [48, 32]);
    }

    #[test]
    fn a_file_has_a_small_picture_and_other_data_has_none() {
        let dir = crate::dialogs::path::sample_folder("home-picture");
        let Small::Ready(size, data) = read_picture(&dir.join("Meadow.png")) else { panic!("no picture") };
        assert_eq!(data.len(), (size[0] * size[1] * 4) as usize);
        let text = dir.join("text.png");
        std::fs::write(&text, b"this is not a picture").unwrap();
        assert!(matches!(read_picture(&text), Small::None));
        assert!(matches!(read_picture(&dir), Small::None));
    }
}
