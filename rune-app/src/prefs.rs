//! Settings that stay when the application closes: a small JSON file in the configuration folder of the user.

use std::path::PathBuf;
use std::time::Duration;

use rune::time::Instant;
use serde_json::{Value, json};

use crate::app::AppState;
use crate::platform;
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
        "styles": st.panels.styles.to_json(),
        // Actions and data of the automation. They belong to the person, not to a document.
        "automate": st.session().v5.automate.save_application(),
        "layout": st.session().v5.layout.save_application(),
        "tools": {
            "autoSelect": st.tools.move_.auto_select,
            "showFrame": st.tools.move_.show_frame,
            "pressureSize": st.tools.paint.pressure_size,
            "pressureOpacity": st.tools.paint.pressure_opacity,
            "speedPressure": st.tools.paint.speed_pressure,
            "contiguous": st.tools.paint.contiguous,
            "desaturate": st.tools.paint.desaturate,
            "smoothing": st.tools.paint.smoothing,
            "tolerance": st.tools.paint.tolerance,
        },
    })
}

fn from_json(st: &mut AppState, v: &Value) {
    if let Some(p) = v["palette"].as_str().and_then(|n| Palette::ALL.into_iter().find(|p| p.label() == n)) {
        st.palette = p;
    }
    st.settings.read(&v["settings"]);
    st.panels.styles.load(&v["styles"]);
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
    let tools = &v["tools"];
    let (m, p) = (&mut st.tools.move_, &mut st.tools.paint);
    for (key, value) in [
        ("autoSelect", &mut m.auto_select),
        ("showFrame", &mut m.show_frame),
        ("pressureSize", &mut p.pressure_size),
        ("pressureOpacity", &mut p.pressure_opacity),
        ("speedPressure", &mut p.speed_pressure),
        ("contiguous", &mut p.contiguous),
        ("desaturate", &mut p.desaturate),
    ] {
        *value = tools[key].as_bool().unwrap_or(*value);
    }
    for (key, value, max) in [("smoothing", &mut p.smoothing, 100.0), ("tolerance", &mut p.tolerance, 255.0)] {
        if let Some(n) = tools[key].as_f64() {
            *value = (n as f32).clamp(0.0, max);
        }
    }
    st.session_mut().v5.layout.load_application(&v["layout"]);
    if v["automate"].is_object()
        && let Err(e) = st.session_mut().v5.automate.load_application(&v["automate"])
    {
        st.error(format!("The saved actions cannot be read. {e}"));
    }
}

/// Saves the settings if they are different from the file. The function looks at them every five seconds at most. The
/// result is the time until the next look.
pub fn save_if_changed(st: &mut AppState) -> Option<Duration> {
    const EVERY: Duration = Duration::from_secs(5);
    let rest = EVERY.saturating_sub(st.saved_settings.0.elapsed());
    if st.headless || !rest.is_zero() {
        return (!st.headless).then_some(rest);
    }
    st.saved_settings.0 = Instant::now();
    if serde_json::to_string_pretty(&to_json(st)).is_ok_and(|t| t != st.saved_settings.1) {
        save(st);
    }
    None
}

/// Writes the settings. A test never writes to the folder of the user.
pub fn save(st: &mut AppState) {
    if st.headless {
        return;
    }
    let text = serde_json::to_string_pretty(&to_json(st)).unwrap_or_default();
    // The text is kept after an error too, so the message comes only one time.
    st.saved_settings.1 = text.clone();
    if let Err(e) = platform::write_settings(&text) {
        st.error(format!("The settings cannot be saved. {e}"));
    }
}

pub fn load(st: &mut AppState) {
    if st.headless {
        return;
    }
    if let Some(v) = platform::read_settings().and_then(|t| serde_json::from_str(&t).ok()) {
        from_json(st, &v);
    }
    if platform::IN_BROWSER {
        // The files of the last visit are not in the memory any more.
        st.recent.clear();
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

    #[test]
    fn tool_options_and_actions_survive_a_round_trip() {
        let mut a = AppState::new(true);
        a.tools.paint.tolerance = 77.0;
        a.tools.paint.pressure_size ^= true;
        a.tools.move_.auto_select ^= true;
        for (id, params) in
            [("view.gridSettings", json!({"spacing": 25, "subdivisions": 5, "style": "dots"})), ("view.rulerSettings", json!({"unit": "mm"}))]
        {
            a.session_mut().dispatch(id, &params).unwrap();
        }
        let saved = to_json(&a);
        let mut b = AppState::new(true);
        assert_ne!(to_json(&b)["tools"], saved["tools"]);
        from_json(&mut b, &saved);
        assert_eq!(to_json(&b)["tools"], saved["tools"]);
        assert_eq!(to_json(&b)["automate"], saved["automate"]);
        assert_eq!(to_json(&b)["layout"], saved["layout"]);
        assert_eq!((saved["layout"]["grid"]["spacing"].as_f64(), saved["layout"]["unit"].as_str()), (Some(25.0), Some("Mm")));
        // A new document gets them too.
        b.add_doc(rattlecraft_engine::session::StudioSession::new_blank("Next", 8, 8, rattlecraft_engine::color::Rgba8::white()));
        assert_eq!(to_json(&b)["layout"], saved["layout"]);
        assert!(b.toasts.is_empty());
    }

    #[test]
    fn a_damaged_file_changes_nothing_and_a_long_list_becomes_shorter() {
        let mut st = AppState::new(true);
        let before = to_json(&st);
        for v in [json!(null), json!([]), json!("text"), json!({"palette": "Pink", "snap": 1, "recent": "a.psd"})] {
            from_json(&mut st, &v);
            assert_eq!(to_json(&st), before);
        }
        let list: Vec<String> = (0..40).map(|i| format!("{i}.psd")).collect();
        from_json(&mut st, &json!({"recent": list, "unknown": {"new": true}}));
        assert_eq!(st.recent.len(), 12);
        // A file that stops in the middle is not JSON, so `load` does not use it.
        let text = to_json(&st).to_string();
        assert!(serde_json::from_str::<Value>(&text[..text.len() / 2]).is_err());
    }
}
