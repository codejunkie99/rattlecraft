//! RattleCraft: the desktop application.
//!
//! `app` holds the state. `shell` builds the window from it. `commands` runs what a person asks for. The engine in
//! `rust-engine` does all work on documents.

use rune::{App, AppSpec, ColorScheme};

mod app;
mod commands;
mod dialogs;
#[cfg(test)]
mod e2e;
mod geometry;
mod jobs;
mod keymap;
mod layers;
mod panels;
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
        // Files on the command line open as documents. The tools of the framework use other arguments.
        for a in std::env::args_os().skip(1).filter(|a| std::path::Path::new(a).is_file()) {
            s.open_file(a);
        }
    }
    s
}

fn main() {
    rune::set_app_id("dev.rattlecraft.studio");
    let spec = AppSpec::<AppState> {
        min_size: Some((1080.0, 680.0)),
        on_key: Some(keymap::on_key),
        poll: Some(AppState::poll),
        scenes: scenes::all(),
        ..AppSpec::new("RattleCraft", (1440.0, 900.0), init, shell::view)
    };
    App::new(spec).color_scheme(ColorScheme::Dark).run();
}
