//! Settings that stay when the application closes: a small JSON file in the configuration folder of the user.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::app::AppState;
use crate::ui::tokens::Palette;

/// The configuration folder of the operating system. None if the system does not name one.
pub fn folder() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else if cfg!(windows) {
        var("APPDATA")?
    } else {
        var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?
    };
    Some(base.join("rattlecraft"))
}

fn to_json(st: &AppState) -> Value {
    json!({
        "palette": st.palette.label(),
        "recent": st.recent.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "rulers": st.view.rulers,
        "snap": st.view.snap,
        "taskBar": st.view.task_bar,
        "pixelGrid": st.view.pixel_grid,
        "settings": st.settings.to_json(),
    })
}

fn from_json(st: &mut AppState, v: &Value) {
    if let Some(p) = v["palette"].as_str().and_then(|n| Palette::ALL.into_iter().find(|p| p.label() == n)) {
        st.palette = p;
    }
    st.settings.read(&v["settings"]);
    if let Some(list) = v["recent"].as_array() {
        st.recent = list.iter().filter_map(Value::as_str).map(PathBuf::from).take(12).collect();
    }
    for (key, value) in
        [("rulers", &mut st.view.rulers), ("snap", &mut st.view.snap), ("taskBar", &mut st.view.task_bar), ("pixelGrid", &mut st.view.pixel_grid)]
    {
        if let Some(b) = v[key].as_bool() {
            *value = b;
        }
    }
}

/// Writes the settings. A test never writes to the folder of the user.
pub fn save(st: &mut AppState) {
    if st.headless {
        return;
    }
    let Some(dir) = folder() else { return };
    let text = serde_json::to_string_pretty(&to_json(st)).unwrap_or_default();
    // A new file and a rename: a stop in the middle leaves the old settings.
    let result = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join("settings.json.new"), text))
        .and_then(|_| std::fs::rename(dir.join("settings.json.new"), dir.join("settings.json")));
    if let Err(e) = result {
        st.error(format!("The settings cannot be saved. {e}"));
    }
}

pub fn load(st: &mut AppState) {
    if st.headless {
        return;
    }
    let text = folder().and_then(|d| std::fs::read_to_string(d.join("settings.json")).ok());
    if let Some(v) = text.and_then(|t| serde_json::from_str(&t).ok()) {
        from_json(st, &v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_wrong_values_are_ignored() {
        let mut a = AppState::new(true);
        a.palette = Palette::Light;
        a.view.rulers = true;
        a.recent = vec!["/tmp/a.psd".into()];
        let mut b = AppState::new(true);
        from_json(&mut b, &to_json(&a));
        assert_eq!((b.palette, b.view.rulers, b.recent.len()), (Palette::Light, true, 1));
        from_json(&mut b, &json!({"palette": 7, "rulers": "yes", "recent": {}}));
        assert_eq!((b.palette, b.view.rulers, b.recent.len()), (Palette::Light, true, 1));
    }
}
