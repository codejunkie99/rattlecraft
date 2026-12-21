//! The colors of the monitor.
//!
//! The engine gives sRGB pixels to the stage, also with a soft proof. A monitor with a larger color space would show
//! them with too much color. This step changes the tiles of the stage to the profile of the monitor. The navigator,
//! the thumbnails and the window itself stay sRGB.

use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use rattlecraft_engine::studio5::color::display::Monitor;

use crate::app::AppState;
use crate::platform;
use crate::render::Render;

/// The setting "Monitor profile".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// The profile that the system gives.
    #[default]
    Automatic,
    Srgb,
    /// The path of an ICC file.
    File(String),
}

impl Choice {
    pub const NAMES: [&str; 3] = ["Automatic", "sRGB", "ICC file…"];

    /// The place in [`Choice::NAMES`].
    pub fn index(&self) -> usize {
        match self {
            Choice::Automatic => 0,
            Choice::Srgb => 1,
            Choice::File(_) => 2,
        }
    }

    /// The text in the settings file.
    pub fn text(&self) -> &str {
        match self {
            Choice::Automatic => "automatic",
            Choice::Srgb => "sRGB",
            Choice::File(path) => path,
        }
    }

    pub fn from_text(text: &str) -> Option<Choice> {
        match text {
            "" => None,
            "automatic" => Some(Choice::Automatic),
            "sRGB" => Some(Choice::Srgb),
            path => Some(Choice::File(path.to_string())),
        }
    }
}

/// The profile in use. It is not in the state of the application, because the tiles do not know the state. `None`: the
/// stage shows sRGB.
static CURRENT: RwLock<Option<Arc<Monitor>>> = RwLock::new(None);

fn current() -> Option<Arc<Monitor>> {
    CURRENT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The pixels of a stage tile in the colors of the monitor.
pub fn tile(rgba: Cow<'_, [u8]>) -> Cow<'_, [u8]> {
    match current() {
        Some(m) => to_monitor(&m, rgba),
        None => rgba,
    }
}

fn to_monitor<'a>(m: &Monitor, rgba: Cow<'a, [u8]>) -> Cow<'a, [u8]> {
    if m.is_identity() {
        return rgba;
    }
    let mut px = rgba.into_owned();
    m.apply(&mut px);
    Cow::Owned(px)
}

/// Uses the setting for the stage. The start of the application and the preferences call this.
pub fn apply(st: &mut AppState) {
    // A test must not depend on the monitor of the computer, and the tests share one process.
    if st.headless {
        return;
    }
    let monitor = load(&st.settings.monitor).unwrap_or_else(|e| {
        st.error(e);
        None
    });
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = monitor.map(Arc::new);
    // The old tiles have the colors of the last setting.
    *st.render.borrow_mut() = Render::default();
}

/// The person selected a line of [`Choice::NAMES`] in the preferences.
pub fn choose(st: &mut AppState, index: usize) {
    match index {
        0 => set(st, Choice::Automatic),
        1 => set(st, Choice::Srgb),
        _ => st.pick_file(|st, p| set(st, Choice::File(p.display().to_string()))),
    }
}

fn set(st: &mut AppState, choice: Choice) {
    // A file that does not work leaves the old setting.
    if matches!(choice, Choice::File(_))
        && let Err(e) = load(&choice)
    {
        st.error(e);
        return;
    }
    st.settings.monitor = choice;
    crate::prefs::save(st);
    apply(st);
}

/// A short text for the preferences: what the stage uses now.
pub fn in_use(choice: &Choice) -> String {
    match (choice, current()) {
        (_, Some(m)) => format!("In use: {}", m.name()),
        (Choice::Automatic, None) if cfg!(target_os = "macos") => "macOS changes the colors for the monitor.".into(),
        (Choice::Automatic, None) => "The system gives no profile, so the stage shows sRGB.".into(),
        _ => "The stage shows sRGB.".into(),
    }
}

/// The monitor of a setting. `None` means sRGB.
fn load(choice: &Choice) -> Result<Option<Monitor>, String> {
    match choice {
        Choice::Automatic => Ok(from_system()),
        Choice::Srgb => Ok(None),
        Choice::File(path) => {
            let icc = platform::read(Path::new(path)).map_err(|e| format!("The monitor profile cannot be read. {e}"))?;
            Monitor::new(&icc).map(Some).map_err(|e| format!("This file does not work as a monitor profile. {e}"))
        }
    }
}

/// The longest time for all programs of the system together.
const LIMIT: Duration = Duration::from_secs(1);
const MAX_OUTPUT: u64 = 64 << 20;

/// The profile that the system has for the first monitor. No profile is not an error.
///
/// macOS and a browser: the window is marked as sRGB, and the system changes its colors, so nothing is necessary here.
/// Windows: the function of the system needs `unsafe` code, which this project does not use. A person can select the file.
fn from_system() -> Option<Monitor> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let end = Instant::now() + LIMIT;
    let file = output("colormgr", &["get-devices-by-kind", "display"], end).as_deref().and_then(profile_path);
    if let Some(m) = file.and_then(|p| platform::read(&p).ok()).and_then(|icc| Monitor::new(&icc).ok()) {
        return Some(m);
    }
    let property = output("xprop", &["-root", "-len", "33554432", "_ICC_PROFILE"], end)?;
    Monitor::new(&property_bytes(&property)?).ok()
}

/// The first ICC file in the text of `colormgr`. The first profile in the list of a device is its default profile.
fn profile_path(text: &str) -> Option<PathBuf> {
    let is_icc = |p: &&str| [".icc", ".icm"].iter().any(|e| p.to_ascii_lowercase().ends_with(e));
    text.lines().filter_map(|l| l.find('/').map(|i| l[i..].trim())).find(is_icc).map(PathBuf::from)
}

/// The bytes in the text of `xprop`: `_ICC_PROFILE(CARDINAL) = 0, 0, 12, 72`.
fn property_bytes(text: &str) -> Option<Vec<u8>> {
    text.split_once('=')?.1.split(',').map(|v| v.trim().parse().ok()).collect()
}

/// The text that a program writes. `None` if the program does not exist or needs more time.
fn output(program: &str, args: &[&str], end: Instant) -> Option<String> {
    let mut child =
        Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let pipe = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    // Another thread reads, so that a program without an end cannot stop the application.
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if pipe.take(MAX_OUTPUT).read_to_end(&mut out).is_ok() {
            let _ = tx.send(out);
        }
    });
    let out = rx.recv_timeout(end.saturating_duration_since(Instant::now())).ok();
    let _ = child.kill();
    let _ = child.wait();
    String::from_utf8(out?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::studio5::color::builtin;

    fn monitor(i: usize) -> Monitor {
        Monitor::new(&builtin::get(i).bytes).unwrap()
    }

    #[test]
    fn a_tile_gets_the_colors_of_the_monitor() {
        let green = [0u8, 255, 0, 40];
        let px = to_monitor(&monitor(builtin::ADOBE_RGB), Cow::Borrowed(&green));
        assert!(px.iter().zip([144u8, 255, 60, 40]).all(|(a, b)| a.abs_diff(b) <= 1), "{px:?}");
        assert_eq!(px[3], 40);
        // An sRGB monitor needs no copy of the pixels.
        assert!(matches!(to_monitor(&monitor(builtin::SRGB), Cow::Borrowed(&green)), Cow::Borrowed(_)));
    }

    #[test]
    fn the_setting_changes_only_when_the_profile_works() {
        let mut st = AppState::new(true);
        assert_eq!(st.settings.monitor, Choice::Automatic);
        choose(&mut st, 1);
        assert_eq!(st.settings.monitor, Choice::Srgb);
        set(&mut st, Choice::File("/no/such/monitor.icc".into()));
        assert_eq!(st.settings.monitor, Choice::Srgb);
        assert_eq!(st.toasts.len(), 1);
        for c in [Choice::Automatic, Choice::Srgb, Choice::File("/a/ä b.icc".into())] {
            assert_eq!(Choice::from_text(c.text()), Some(c.clone()));
            assert!(c.index() < Choice::NAMES.len());
        }
        assert_eq!(Choice::from_text(""), None);
    }

    #[test]
    fn the_texts_of_the_system_programs() {
        let text = "Object Path:   /org/freedesktop/ColorManager/devices/xrandr_1\nModel:         U3415W\n\
                    Profile 1:     icc-1f2e\n               /home/a b/.local/share/icc/edid-1.icc\n\
                    Profile 2:     icc-77\n               /usr/share/color/icc/other.icm\n";
        assert_eq!(profile_path(text), Some(PathBuf::from("/home/a b/.local/share/icc/edid-1.icc")));
        assert_eq!(profile_path("Object Path: /org/freedesktop/x\n"), None);
        assert_eq!(property_bytes("_ICC_PROFILE(CARDINAL) = 0, 0, 12, 255\n"), Some(vec![0, 0, 12, 255]));
        assert_eq!(property_bytes("_ICC_PROFILE(CARDINAL) = 0, 300\n"), None);
        assert_eq!(property_bytes("_ICC_PROFILE:  not found.\n"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_is_missing_or_slow_gives_nothing() {
        let start = Instant::now();
        assert_eq!(output("rattlecraft-no-such-program", &[], start + LIMIT), None);
        assert_eq!(output("sleep", &["20"], start + Duration::from_millis(100)), None);
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(output("echo", &["a"], Instant::now() + Duration::from_secs(10)).as_deref(), Some("a\n"));
    }
}
