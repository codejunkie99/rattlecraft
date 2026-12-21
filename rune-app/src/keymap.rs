//! Keys. One table holds all shortcuts. The menus, the tooltips and the list of shortcuts read the same table.

use std::sync::LazyLock;

use rune::{Key, KeyEvent, Tx};
use serde_json::json;

use crate::app::AppState;
use crate::commands;
use crate::tools::input::debug_text;
use crate::tools::{self, GROUPS, Tool, paint, type_};

/// A key with its modifiers. `key` is a lower-case character or the name of a key, for example "delete".
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub cmd: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl Chord {
    /// Reads a text like "Cmd+Shift+N", "F12" or "Delete".
    pub fn parse(s: &str) -> Option<Chord> {
        let mut c = Chord { cmd: false, alt: false, shift: false, key: String::new() };
        let mut rest = s;
        while let Some((m, tail)) = rest.split_once('+').filter(|(m, t)| !m.is_empty() && !t.is_empty()) {
            match m {
                "Cmd" | "Ctrl" => c.cmd = true,
                "Alt" => c.alt = true,
                "Shift" => c.shift = true,
                _ => return None,
            }
            rest = tail;
        }
        c.key = rest.to_lowercase();
        (!c.key.is_empty()).then_some(c)
    }

    /// The text for menus, in the form of the operating system.
    pub fn label(&self) -> String {
        let mut key = match self.key.as_str() {
            "backspace" => "Backspace".to_string(),
            "delete" => "Delete".to_string(),
            "tab" => "Tab".to_string(),
            k if k.len() > 1 && k.starts_with('f') => k.to_uppercase(),
            k => k.to_uppercase(),
        };
        if cfg!(target_os = "macos") {
            for (on, sign) in [(self.cmd, "⌘"), (self.shift, "⇧"), (self.alt, "⌥")] {
                if on {
                    key.insert_str(0, sign);
                }
            }
            return key;
        }
        let mut out = String::new();
        for (on, name) in [(self.cmd, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            if on {
                out.push_str(name);
            }
        }
        out + &key
    }
}

/// Shortcuts that the catalog does not have.
const MORE: &[(&str, &str)] = &[
    ("Cmd++", "view.zoomIn"),
    ("Backspace", "edit.clear"),
    ("Cmd+Y", "edit.redo"),
    ("Cmd+Shift+K", "edit.search"),
    ("Cmd+Shift+P", "edit.search"),
];

static CHORDS: LazyLock<Vec<(Chord, &'static str)>> = LazyLock::new(|| {
    let mut v: Vec<(Chord, &'static str)> = Vec::new();
    let from_catalog = commands::all().filter_map(|c| Some((c.shortcut?, c.id)));
    for (text, id) in from_catalog.chain(MORE.iter().copied()) {
        // Single letters belong to the tools.
        if let Some(c) = Chord::parse(text).filter(|c| c.cmd || c.key.len() > 1)
            && !v.iter().any(|(other, _)| *other == c)
        {
            v.push((c, id));
        }
    }
    v
});

/// The shortcut of a command for menus and tooltips.
pub fn shortcut(id: &str) -> Option<String> {
    let c = commands::spec(id)?;
    Some(Chord::parse(c.shortcut?)?.label())
}

fn find(c: &Chord) -> Option<&'static str> {
    CHORDS.iter().find(|(k, _)| k == c).map(|(_, id)| *id)
}

/// The key of an event as a chord. A character key has its own name. Other keys have the name of the framework.
fn chord(ev: &KeyEvent) -> Option<Chord> {
    let m = &ev.mods;
    let mut c = Chord { cmd: m.cmd || m.ctrl, alt: m.alt, shift: m.shift, key: String::new() };
    c.key = match &ev.key {
        Key::Command(k) => {
            c.cmd = true;
            k.to_lowercase().collect()
        }
        Key::Text(t) => t.to_lowercase(),
        Key::Escape => "escape".into(),
        Key::Enter => "enter".into(),
        Key::Backspace => "backspace".into(),
        other => name_of(&debug_text!(other)?),
    };
    Some(c)
}

/// "ArrowLeft" and "Left" are the same key. A function key can be "F5" or "F(5)".
fn name_of(debug: &str) -> String {
    debug.trim_start_matches("Arrow").replace(['(', ')'], "").to_lowercase()
}

/// Gets each key that no text field used.
pub fn on_key(st: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let used = handle(st, ev);
    st.flush(tx);
    used
}

fn handle(st: &mut AppState, ev: &KeyEvent) -> bool {
    match ev.key {
        Key::Escape => return escape(st),
        Key::Enter if !st.is_typing_text() => return enter(st),
        _ => {}
    }
    if type_::key(st, ev) {
        return true;
    }
    if crate::panels::timeline::key(st, ev) {
        return true;
    }
    let Some(c) = chord(ev) else { return false };
    if st.dialog.is_some() {
        return dialog_key(st, ev, &c);
    }
    if let Some(id) = find(&c) {
        return if commands::enabled(st, id) { st.cmd(id) } else { false };
    }
    // The search field of an open menu or of the command search gets letters from the framework.
    if c.cmd || c.alt || st.home || st.controls.typing.is_some() {
        return false;
    }
    single_key(st, &c)
}

/// A dialog keeps the zoom keys and the undo key of the document away from the menu, but not from the person.
fn dialog_key(st: &mut AppState, ev: &KeyEvent, c: &Chord) -> bool {
    let Some(mut d) = st.dialog.take() else { return false };
    let used = d.key(st, ev);
    if st.dialog.is_none() {
        st.dialog = Some(d);
    }
    if used {
        return true;
    }
    match find(c) {
        Some(id @ ("view.zoomIn" | "view.zoomOut" | "view.fitOnScreen" | "view.actualPixels")) => st.cmd(id),
        _ => false,
    }
}

/// Closes the top thing first: the number field, a list, a menu, the dialog, then the unfinished work of the tool.
fn escape(st: &mut AppState) -> bool {
    if st.cancel_typing() || st.controls.open_select.take().is_some() {
        return true;
    }
    if st.menu.is_open() {
        st.menu.close();
        return true;
    }
    if st.cancel_dialog() || tools::cancel(st) {
        return true;
    }
    if st.quick_mask {
        st.toggle_quick_mask();
        return true;
    }
    std::mem::take(&mut st.view.clean) || st.view.compare.take().is_some()
}

fn enter(st: &mut AppState) -> bool {
    if st.controls.typing.is_some() {
        st.commit_typing();
        return true;
    }
    if st.dialog.is_some() { st.confirm_dialog() } else { tools::confirm(st) }
}

fn single_key(st: &mut AppState, c: &Chord) -> bool {
    match c.key.as_str() {
        "[" => st.step_tip_size(false),
        "]" => st.step_tip_size(true),
        "{" => st.step_tip_hardness(false),
        "}" => st.step_tip_hardness(true),
        "x" => {
            let s = st.session_mut();
            std::mem::swap(&mut s.foreground, &mut s.background);
        }
        "d" => {
            let s = st.session_mut();
            (s.foreground, s.background) = (rattlecraft_engine::color::Rgba8::black(), rattlecraft_engine::color::Rgba8::white());
        }
        "q" => {
            st.cmd("view.toggleQuickMask");
        }
        "\\" => {
            st.cmd("view.toggleCompare");
        }
        "left" | "right" | "up" | "down" => {
            let n = if c.shift { 10 } else { 1 };
            let (dx, dy) = match c.key.as_str() {
                "left" => (-n, 0),
                "right" => (n, 0),
                "up" => (0, -n),
                _ => (0, n),
            };
            return st.tools.tool == Tool::Move && st.nudge(dx, dy);
        }
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() => digit(st, k.as_bytes()[0] - b'0'),
        k => {
            let Some((group, _)) = GROUPS.iter().find(|(_, tools)| tools[0].key() == k) else { return false };
            st.cycle_tool(*group);
        }
    }
    true
}

/// A digit sets the opacity of the tip, or of the layer if the tool has no tip: 1 is 10 %, 0 is 100 %.
fn digit(st: &mut AppState, d: u8) {
    let percent = if d == 0 { 100.0 } else { d as f32 * 10.0 };
    let tool = st.tools.tool;
    if tool.has_tip() {
        st.tools.paint.set_tip(tool, |t: &mut paint::Tip| t.opacity = percent);
    } else {
        st.apply("layer.setOpacity", &json!({"opacity": (percent * 2.55).round() as u32}));
    }
}

#[cfg(test)]
mod tests {
    use rune::Mods;

    use super::*;

    fn press(s: &mut AppState, key: Key, mods: Mods) -> bool {
        handle(s, &KeyEvent { key, mods })
    }

    #[test]
    fn chords_have_one_form() {
        let c = Chord::parse("Cmd+Alt+Shift+W").unwrap();
        assert_eq!(c, Chord::parse("Shift+Alt+Cmd+w").unwrap());
        assert_eq!(Chord::parse("Cmd++").unwrap().key, "+");
        assert_eq!(Chord::parse("F12").unwrap().key, "f12");
        assert_eq!(Chord::parse("Q").unwrap(), Chord { cmd: false, alt: false, shift: false, key: "q".into() });
        assert_eq!(name_of("ArrowLeft"), "left");
        assert_eq!(name_of("F(5)"), "f5");
    }

    #[test]
    fn two_commands_do_not_share_a_shortcut() {
        let mut seen: std::collections::HashMap<Chord, &str> = Default::default();
        for c in commands::all() {
            if let Some(k) = c.shortcut.and_then(Chord::parse)
                && let Some(other) = seen.insert(k, c.id)
            {
                panic!("{} and {other} both use {:?}", c.id, c.shortcut);
            }
        }
    }

    #[test]
    fn keys_reach_commands_tools_and_colors() {
        let mut s = AppState::new(true);
        let none = Mods::default();
        let cmd = Mods { cmd: true, ..none };
        assert!(press(&mut s, Key::Text("b".into()), none));
        assert_eq!(s.tools.tool, Tool::Brush);
        assert!(press(&mut s, Key::Text("b".into()), none));
        assert_eq!(s.tools.tool, Tool::Pencil);
        press(&mut s, Key::Text("4".into()), none);
        assert_eq!(s.tools.paint.tip(Tool::Pencil).opacity, 40.0);
        press(&mut s, Key::Command('a'), cmd);
        assert!(s.session().doc.has_selection);
        press(&mut s, Key::Command('i'), Mods { shift: true, ..cmd });
        assert_eq!(s.session().doc.selection.get(3, 3), 0);
        let fg = s.session().foreground;
        press(&mut s, Key::Text("x".into()), none);
        assert_eq!(s.session().background, fg);
        // Escape has nothing to close.
        assert!(!press(&mut s, Key::Escape, none));
    }

    #[test]
    fn labels_have_the_form_of_the_operating_system() {
        let label = |s: &str| Chord::parse(s).expect("a correct shortcut").label();
        let all = label("Cmd+Alt+Shift+W");
        assert_eq!(all, if cfg!(target_os = "macos") { "⌥⇧⌘W" } else { "Ctrl+Alt+Shift+W" });
        // A key without modifiers has the same name on all systems.
        assert_eq!(label("F5"), "F5");
        assert_eq!(label("Backspace"), "Backspace");
    }
}
