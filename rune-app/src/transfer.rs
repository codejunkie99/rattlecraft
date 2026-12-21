//! Files and pictures from other programs: file drop and the clipboard of the system.
//!
//! The clipboard of a session keeps the pixels, their position and the size of the source document. The clipboard of
//! the system keeps a PNG file only. After Copy, the window gives the PNG file to the system. At Paste, the window reads
//! the system. If the picture there is equal to the picture of the session, the session pastes its own copy, so the
//! position stays. If it is different, another program made it, and the session gets this picture first.

use std::path::{Path, PathBuf};

use rattlecraft_engine::studio5::project::clipboard::Clipboard;
use rune::{ClipboardContent, ClipboardImage, Tx};
use serde_json::json;

use crate::app::AppState;
use crate::commands;

/// What the window must do with the clipboard of the system when the handler of the press or the key returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Give the copy of the session to the system.
    Write,
    /// Read the system, and then run this paste command.
    Read(String),
}

const COPIES: [&str; 3] = ["edit.copy", "edit.copyMerged", "edit.cut"];

pub fn is_copy(id: &str) -> bool {
    COPIES.contains(&id)
}

pub fn is_paste(id: &str) -> bool {
    id == "edit.paste" || id.starts_with("edit.pasteSpecial.")
}

/// Does the clipboard request of the last command.
pub fn flush(st: &mut AppState, tx: &mut Tx) {
    match st.clipboard_request.take() {
        Some(Request::Write) => write(st, tx),
        Some(Request::Read(id)) => tx.read_clipboard(move |st: &mut AppState, content, _| {
            receive(st, content);
            commands::execute(st, &id, &json!({}));
        }),
        None => {}
    }
}

fn write(st: &mut AppState, tx: &mut Tx) {
    let Some(copied) = st.session().clipboard.clone() else { return };
    match copied.to_png().map(ClipboardImage::from_png) {
        Ok(Some(image)) => tx.copy_rich(ClipboardContent::default().with_image(image)),
        // The copy in the session is complete. Only other programs do not get it.
        Ok(None) => st.info("Other programs cannot paste this copy, because it is larger than the limit of the system"),
        Err(e) => st.info(format!("Other programs cannot paste this copy. {e}")),
    }
}

/// Puts the picture of another program into the clipboard of the session.
fn receive(st: &mut AppState, content: &ClipboardContent) {
    let Some(image) = content.image() else { return };
    let Ok(new) = Clipboard::from_image_bytes("Clipboard", image.png()) else { return };
    if st.session().clipboard.as_ref().is_none_or(|old| !same_picture(old, &new)) {
        st.session_mut().clipboard = Some(new);
    }
}

/// Compares the visible pixels. A system can write new color values for transparent pixels.
fn same_picture(a: &Clipboard, b: &Clipboard) -> bool {
    let (a, b) = (&a.pixels, &b.pixels);
    (a.w, a.h) == (b.w, b.h)
        && a.data.chunks_exact(4).zip(b.data.chunks_exact(4)).all(|(p, q)| p[3] == q[3] && (p[3] < 255 || p == q))
}

// ---- File drop ----

/// Where the person drops the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The tabs or the start page: each file opens in its own tab.
    Tabs,
    /// The canvas: each picture becomes a smart object of the open document.
    Canvas,
}

/// The command that reads a file which is not a picture.
fn reader(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    Some(match ext.as_str() {
        "obj" | "stl" | "ply" | "gltf" | "glb" => "scene3d.import",
        "abr" | "gbr" | "gih" | "vbr" => "brush.import",
        "aco" | "act" | "ase" | "gpl" | "pal" | "grd" | "ggr" | "pat" => "presets.import",
        _ => return None,
    })
}

/// Opens or places the dropped files. The person gets one message if some files fail.
pub fn drop_files(st: &mut AppState, files: &[PathBuf], target: Target) {
    let target = if st.home { Target::Tabs } else { target };
    let mut failed = Vec::new();
    for path in files {
        let params = json!({"path": path.display().to_string()});
        let result = match (reader(path), target) {
            (Some(id), Target::Canvas) => st.session_mut().dispatch(id, &params).map(|_| ()),
            (Some(id), Target::Tabs) if id != "scene3d.import" => st.session_mut().dispatch(id, &params).map(|_| ()),
            (_, Target::Tabs) => {
                // `open_file` shows its own message.
                st.open_file(path);
                Ok(())
            }
            (None, Target::Canvas) => st.session_mut().dispatch("file.placeEmbedded", &params).map(|_| ()),
        };
        if let Err(e) = result {
            failed.push(format!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    st.touch();
    if let Some(first) = failed.first() {
        let more = failed.len() - 1;
        st.error(if more == 0 { format!("Cannot place {first}") } else { format!("Cannot place {first}. {more} more files failed.") });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::raster::Surface;

    fn picture(seed: u8) -> Clipboard {
        let mut s = Surface::blank(4, 3);
        for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[seed, i as u8 * 9, 40, 255]);
        }
        Clipboard::from_surface(&s).unwrap()
    }

    #[test]
    fn a_picture_of_another_program_replaces_the_copy_of_the_session() {
        let mut st = AppState::new(true);
        let mut own = picture(10);
        (own.x, own.y) = (7, 9);
        st.session_mut().clipboard = Some(own.clone());
        let content = |c: &Clipboard| ClipboardContent::default().with_image(ClipboardImage::from_png(c.to_png().unwrap()).unwrap());
        receive(&mut st, &content(&own));
        assert_eq!(st.session().clipboard.as_ref().map(|c| (c.x, c.y)), Some((7, 9)), "the same picture keeps its position");
        receive(&mut st, &content(&picture(200)));
        assert_eq!(st.session().clipboard.as_ref().unwrap().pixels.data[0], 200);
        receive(&mut st, &ClipboardContent::default());
        assert_eq!(st.session().clipboard.as_ref().unwrap().pixels.data[0], 200, "no picture in the system: the copy stays");
    }

    #[test]
    fn dropped_files_go_to_the_command_that_reads_them() {
        assert_eq!(reader(Path::new("/a/Cup.OBJ")), Some("scene3d.import"));
        assert_eq!(reader(Path::new("ink.abr")), Some("brush.import"));
        assert_eq!(reader(Path::new("sky.png")), None);
        assert_eq!(reader(Path::new("README")), None);
        assert!(is_copy("edit.cut") && is_paste("edit.paste") && !is_paste("edit.fill"));
    }
}
