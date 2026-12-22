//! RattleCraft: the desktop application.
//!
//! `app` holds the state. `shell` builds the window from it. `commands` runs what a person asks for. The engine in
//! `rust-engine` does all work on documents.

use rune::{App, AppSpec, ColorScheme};

mod app;
mod commands;
#[cfg(not(target_arch = "wasm32"))]
mod control;
mod dialogs;
mod display;
#[cfg(test)]
mod e2e;
mod geometry;
mod jobs;
mod keymap;
mod layers;
mod panels;
mod platform;
mod prefs;
mod preview;
mod render;
mod scenes;
mod shell;
mod tools;
mod transfer;
mod ui;
mod widgets;

use app::AppState;

fn init() -> AppState {
    let headless = rune::is_headless();
    let mut s = AppState::new(headless);
    if !headless {
        prefs::load(&mut s);
        display::apply(&mut s);
        // Files on the command line open as documents. The tools of the framework use other arguments.
        for a in std::env::args_os().skip(1).filter(|a| std::path::Path::new(a).is_file()) {
            s.open_file(a);
        }
    }
    s
}

/// Opens the files that the system gives to the running program, for example after a double click in the Finder of macOS.
/// Linux uses this function for `file://` addresses only. For paths, see `init`.
fn open_files(s: &mut AppState, files: &[std::path::PathBuf], _: &mut rune::Tx) {
    transfer::drop_files(s, files, transfer::Target::Tabs);
}

/// Starts the application. On the desktop the function returns when the last window closes. In a web page the browser
/// calls it when the page is ready.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(start))]
pub fn start() {
    rune::set_app_id("dev.rattlecraft.studio");
    platform::prepare();
    let spec = AppSpec::<AppState> {
        min_size: Some((1080.0, 680.0)),
        on_key: Some(keymap::on_key),
        poll: Some(AppState::poll),
        scenes: scenes::all(),
        ..AppSpec::new("RattleCraft", (1440.0, 900.0), init, shell::view)
    };
    let app = App::new(spec).color_scheme(ColorScheme::Dark).on_quit_request(dialogs::close::on_quit_request).on_open_files(open_files);
    // Without a window, `rattlecraft-cli control` does the same work.
    #[cfg(not(target_arch = "wasm32"))]
    match control::options(std::env::args_os().skip(1)) {
        Some(Err(e)) => {
            eprintln!("RattleCraft: {e}");
            std::process::exit(2);
        }
        Some(Ok(io)) if !rune::is_headless() => control::connect(app.handle(), io),
        _ => {}
    }
    #[cfg(target_arch = "wasm32")]
    platform::connect(app.handle());
    app.run();
}
