//! What is different between the desktop and the browser: files, downloads, settings, the file window and threads.
//!
//! A web page has no file system. The engine keeps its files in the memory there, see
//! `rattlecraft_engine::studio5::memory_files`. A picked file goes into this memory, and a file in the folder for downloads
//! goes to the person as a download.

use std::path::{Path, PathBuf};

pub use rattlecraft_engine::studio5::clock::IN_BROWSER;
use rattlecraft_engine::studio5::memory_files;
pub use system::*;

pub fn is_dir(p: &Path) -> bool {
    if IN_BROWSER { memory_files::is_dir(p) } else { p.is_dir() }
}

pub fn is_file(p: &Path) -> bool {
    if IN_BROWSER { memory_files::is_file(p) } else { p.is_file() }
}

pub fn exists(p: &Path) -> bool {
    if IN_BROWSER { memory_files::is_file(p) || memory_files::is_dir(p) } else { p.exists() }
}

/// The number of bytes in a file. None if the path is not a file.
pub fn size(p: &Path) -> Option<u64> {
    if IN_BROWSER { memory_files::size(p) } else { std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len()) }
}

pub fn read(p: &Path) -> Result<Vec<u8>, String> {
    if IN_BROWSER { memory_files::read(p) } else { std::fs::read(p).map_err(|e| e.to_string()) }
}

pub fn remove(p: &Path) -> Result<(), String> {
    if IN_BROWSER { memory_files::remove(p) } else { std::fs::remove_file(p).map_err(|e| e.to_string()) }
}

/// The file that the person gets when they save a document to this path. In the browser, only the folder for downloads goes to
/// the person. A picked file is outside of it, so its document moves into this folder.
pub fn file_to_save(p: &Path) -> PathBuf {
    if IN_BROWSER { in_downloads(p) } else { p.to_path_buf() }
}

fn in_downloads(p: &Path) -> PathBuf {
    if p.starts_with(memory_files::DOWNLOADS) { p.to_path_buf() } else { Path::new(memory_files::DOWNLOADS).join(p.file_name().unwrap_or_default()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_file_is_saved_as_a_download() {
        assert_eq!(in_downloads(Path::new("test.psd")), Path::new("Downloads").join("test.psd"));
        assert_eq!(in_downloads(&Path::new("Downloads").join("b").join("c.png")), Path::new("Downloads").join("b").join("c.png"));
        assert_eq!(file_to_save(Path::new("/pictures/a.psd")), Path::new("/pictures/a.psd"), "the desktop keeps the folder");
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod system {
    use std::path::{Path, PathBuf};

    /// Only the browser needs a preparation.
    pub fn prepare() {}

    /// On the desktop, the application asks before it ends.
    pub fn set_unsaved(_: bool) {}

    pub fn read_settings() -> Option<String> {
        std::fs::read_to_string(crate::prefs::folder()?.join("settings.json")).ok()
    }

    pub fn write_settings(text: &str) -> Result<(), String> {
        let Some(dir) = crate::prefs::folder() else { return Ok(()) };
        // A new file and a rename: a stop in the middle leaves the old settings.
        std::fs::create_dir_all(&dir)
            .and_then(|_| std::fs::write(dir.join("settings.json.new"), text))
            .and_then(|_| std::fs::rename(dir.join("settings.json.new"), dir.join("settings.json")))
            .map_err(|e| e.to_string())
    }

    /// Runs work that the window does not wait for.
    pub fn spawn(work: impl FnOnce() + Send + 'static) {
        std::thread::spawn(work);
    }

    /// The framework opens the file window on the desktop.
    pub fn show_file_window() -> Result<(), String> {
        Err("The file window of the browser is only in the browser.".into())
    }

    pub fn picked_file() -> Option<Result<PathBuf, String>> {
        None
    }

    pub fn download(_: &Path, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
mod system {
    use std::cell::{Cell, RefCell};
    use std::path::{Path, PathBuf};

    use js_sys::futures::{JsFuture, spawn_local};
    use rattlecraft_engine::studio5::{clock, memory_files};
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use web_sys::{Blob, Event, File, HtmlAnchorElement, HtmlInputElement, Storage, Url};

    use crate::app::AppState;

    const SETTINGS: &str = "rattlecraft.settings";
    /// A download starts after the click returns, so the address of the data stays valid for this time.
    const KEEP_MS: i32 = 60_000;

    thread_local! {
        static HANDLE: RefCell<Option<rune::AppHandle<AppState>>> = const { RefCell::new(None) };
        static PICKED: RefCell<Option<Result<PathBuf, String>>> = const { RefCell::new(None) };
        static UNSAVED: Cell<bool> = const { Cell::new(false) };
    }

    /// Gives the clock of the browser to the engine. This comes before the first session. A page that closes loses its
    /// documents, so the browser asks the person first if a document has changes.
    pub fn prepare() {
        clock::set_browser_clock(js_sys::Date::now);
        let ask = Closure::<dyn Fn(Event)>::new(|e: Event| {
            if UNSAVED.with(Cell::get) {
                e.prevent_default();
            }
        });
        if let Some(w) = web_sys::window() {
            let _ = w.add_event_listener_with_callback("beforeunload", ask.as_ref().unchecked_ref());
        }
        // The page needs the function until its end.
        ask.forget();
    }

    /// Tells if a document has changes that are not in a file.
    pub fn set_unsaved(unsaved: bool) {
        UNSAVED.with(|u| u.set(unsaved));
    }

    /// Keeps the handle that wakes the window when a file is ready.
    pub fn connect(handle: rune::AppHandle<AppState>) {
        HANDLE.with(|h| *h.borrow_mut() = Some(handle));
    }

    fn storage() -> Option<Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    pub fn read_settings() -> Option<String> {
        storage()?.get_item(SETTINGS).ok()?
    }

    pub fn write_settings(text: &str) -> Result<(), String> {
        // A private window can have no storage. Then the settings end with the page.
        let Some(s) = storage() else { return Ok(()) };
        s.set_item(SETTINGS, text).map_err(|_| "The storage of the browser is full or blocked.".into())
    }

    /// The browser has one thread for the window, so the work runs now.
    pub fn spawn(work: impl FnOnce() + Send + 'static) {
        work();
    }

    fn answer(result: Result<PathBuf, String>) {
        PICKED.with(|p| *p.borrow_mut() = Some(result));
        HANDLE.with(|h| {
            if let Some(h) = h.borrow().as_ref() {
                h.update(|_, _| {});
            }
        });
    }

    /// The file that the person picked. It is already in the memory.
    pub fn picked_file() -> Option<Result<PathBuf, String>> {
        PICKED.with(|p| p.borrow_mut().take())
    }

    /// Opens the file window of the browser. The answer comes later through [`picked_file`].
    pub fn show_file_window() -> Result<(), String> {
        let error = || "The browser cannot open its file window.".to_string();
        let document = web_sys::window().and_then(|w| w.document()).ok_or_else(error)?;
        let input = document.create_element("input").map_err(|_| error())?;
        let input: HtmlInputElement = input.dyn_into().map_err(|_| error())?;
        input.set_type("file");
        let source = input.clone();
        let changed = Closure::once_into_js(move || {
            if let Some(file) = source.files().and_then(|f| f.get(0)) {
                spawn_local(async move { answer(read_file(file).await) });
            }
        });
        input.add_event_listener_with_callback("change", changed.unchecked_ref()).map_err(|_| error())?;
        input.click();
        Ok(())
    }

    async fn read_file(file: File) -> Result<PathBuf, String> {
        let name = file.name();
        let buffer = JsFuture::from(file.array_buffer()).await.map_err(|_| format!("The browser cannot read {name}."))?;
        memory_files::put(Path::new(&name), js_sys::Uint8Array::new(&buffer).to_vec())
    }

    /// Gives a file to the person as a download.
    pub fn download(path: &Path, bytes: &[u8]) -> Result<(), String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let error = || format!("The browser cannot download {name}.");
        let window = web_sys::window().ok_or_else(error)?;
        let link = window.document().ok_or_else(error)?.create_element("a").map_err(|_| error())?;
        let link: HtmlAnchorElement = link.dyn_into().map_err(|_| error())?;
        let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
        let data = Blob::new_with_u8_array_sequence(&parts).map_err(|_| error())?;
        let url = Url::create_object_url_with_blob(&data).map_err(|_| error())?;
        link.set_href(&url);
        link.set_download(&name);
        link.click();
        let release = Closure::once_into_js(move || {
            let _ = Url::revoke_object_url(&url);
        });
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(release.unchecked_ref(), KEEP_MS);
        Ok(())
    }
}
