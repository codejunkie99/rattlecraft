//! The list of all keys: commands in the order of the menus, tools, and keys for work on the picture.

use rune::{El, Key, KeyEvent, TextEdit, col, el, row, text};

use super::path::{FOOT, HEAD, edit_of, key_name, text_field, window};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::tools::Tool;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Ui, measure};
use crate::{commands, keymap};

/// Keys that belong to no command. `keymap.rs` has the code for them.
const FIXED: [(&str, &str); 13] = [
    ("Smaller or larger tip", "[  ]"),
    ("Softer or harder tip", "{  }"),
    ("Exchange the foreground and background colors", "X"),
    ("Black and white as colors", "D"),
    ("Quick mask", "Q"),
    ("Compare with the state before", "\\"),
    ("Opacity of the tool or layer, 10 % to 100 %", "1 to 0"),
    ("Move the layer, or the outline with a selection tool, by 1 px", "Arrow keys"),
    ("Move the layer or the outline by 10 px", "Shift + arrow keys"),
    ("Move the selected pixels with each tool", "Ctrl or Cmd + arrow keys"),
    ("Next tool of the group", "Shift + tool key"),
    ("Confirm", "Enter"),
    ("Cancel or close", "Esc"),
];

/// Keys that change a drag or a press on the picture. The modules in `tools` and `transform.rs` have the code for them.
const POINTER: [(&str, &str); 34] = [
    ("Selection: add to the selection", "Shift at the start"),
    ("Selection: remove from the selection", "Alt at the start"),
    ("Selection: keep the common part", "Shift + Alt at the start"),
    ("Selection: move the outline", "Drag inside the selection"),
    ("Each tool without a function for this key: move", "Ctrl or Cmd at the start"),
    ("Move: move a copy", "Alt at the start"),
    ("Marquee, shape, crop: equal sides", "Shift during the drag"),
    ("Marquee, shape, crop: start at the center", "Alt during the drag"),
    ("Polygonal lasso: close the shape", "Double press"),
    ("Line, gradient, ruler, polygon: steps of 45°", "Shift"),
    ("Brush: straight line from the last stroke", "Shift + press"),
    ("Brush, pencil, gradient: take a color", "Alt + press"),
    ("Clone stamp, healing brush: set the source", "Alt + press"),
    ("Dodge and burn, blur and sharpen: change to the other one", "Alt"),
    ("Eyedropper: set the background color", "Alt + press"),
    ("Pen: move only one handle", "Alt during the drag"),
    ("Pen: make a corner from a point", "Alt + press"),
    ("Pen: select and move points", "Ctrl or Cmd"),
    ("Pen: end the path", "Double press"),
    ("Transform: change the option for the proportions", "Shift + handle"),
    ("Transform: keep the center", "Alt + handle"),
    ("Transform: distort", "Ctrl or Cmd + handle"),
    ("Transform: skew", "Ctrl or Cmd + Shift + side"),
    ("Transform: perspective", "Ctrl or Cmd + Shift + Alt + corner"),
    ("Transform: rotate in steps of 15°", "Shift"),
    ("Transform: confirm", "Double press inside"),
    ("Zoom tool: zoom out", "Alt + press"),
    ("Hand tool: fit the picture on the screen", "Double press"),
    ("Zoom", "Wheel"),
    ("Zoom on a touchpad", "Pinch"),
    ("Zoom, if the wheel moves the view", "Ctrl, Cmd or Alt + wheel"),
    ("Move the view to the side", "Shift + wheel"),
    ("Move the view on a touchpad", "Two fingers"),
    ("Type: select a part of the text", "Shift + arrow keys"),
];

struct Group {
    name: String,
    keys: Vec<(String, String)>,
}

fn groups() -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for c in commands::all() {
        let Some(keys) = keymap::shortcut(c.id) else { continue };
        let menu = c.menu.split('/').next().unwrap_or(c.menu);
        let line = (c.label.trim_end_matches('…').to_string(), keys);
        match out.iter_mut().find(|g| g.name == menu) {
            Some(g) => g.keys.push(line),
            None => out.push(Group { name: menu.to_string(), keys: vec![line] }),
        }
    }
    let tools = Tool::all().filter(|t| !t.key().is_empty()).map(|t| (t.name().to_string(), t.key().to_string())).collect();
    out.push(Group { name: "Tools".into(), keys: tools });
    for (name, keys) in [("Work on the picture", &FIXED[..]), ("Keys with the pointer", &POINTER[..])] {
        out.push(Group { name: name.into(), keys: keys.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() });
    }
    out
}

/// The lines that have all words of the query in the name, the keys or the name of the group.
fn filter<'a>(groups: &'a [Group], query: &str) -> Vec<(&'a str, Vec<&'a (String, String)>)> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    groups
        .iter()
        .filter_map(|g| {
            let keys: Vec<_> = g
                .keys
                .iter()
                .filter(|(name, keys)| {
                    let all = format!("{} {} {}", name, keys, g.name).to_lowercase();
                    words.iter().all(|w| all.contains(w))
                })
                .collect();
            (!keys.is_empty()).then_some((g.name.as_str(), keys))
        })
        .collect()
}

const W: f32 = 600.0;
const H: f32 = 480.0;

pub struct Shortcuts {
    query: TextEdit,
    groups: Vec<Group>,
}

pub fn open(st: &mut AppState) {
    st.open_dialog(Shortcuts { query: TextEdit::new(""), groups: groups() });
}

impl Dialog for Shortcuts {
    fn title(&self, _st: &AppState) -> String {
        "Keyboard shortcuts".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Plain { w: W, h: H + HEAD + FOOT }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let inner = W - 32.0;
        let found = filter(&self.groups, &self.query.text);
        let mut list = col().w(inner - 12.0);
        for (name, keys) in &found {
            list = list.child(ui.section(name));
            for (label, key) in keys {
                let key_w = measure::small(key) + 14.0;
                list = list.child(
                    row()
                        .w(inner - 12.0)
                        .h(28.0)
                        .items_center()
                        .justify_between()
                        .child(text(measure::fit(label, inner - 40.0 - key_w, 12.0, 450.0)).font(TY).color(t.text2))
                        .child(
                            row()
                                .h(20.0)
                                .w(key_w.ceil())
                                .radius(4.0)
                                .center()
                                .fill(t.control)
                                .child(text(key.clone()).font(TY_SMALL_MED).color(t.text)),
                        ),
                );
            }
            list = list.child(ui.gap(12.0));
        }
        if found.is_empty() {
            list = list.child(ui.empty("No shortcut found", "Try another word, a menu name or a key.", None));
        }
        let count: usize = found.iter().map(|(_, k)| k.len()).sum();
        let body =
            el().size(W, H)
                .child(row().absolute(16.0, 0.0).child(text_field(ui, "shortcuts-query", &self.query, "Search shortcuts", inner, |st| {
                    edit_of(st, |d: &mut Shortcuts| &mut d.query)
                })))
                .child(col().key("shortcuts-list").absolute(16.0, 40.0).size(inner, H - 48.0).scroll(scroll()).child(list));
        window(ui, "Keyboard shortcuts", [W, H], body, ui.hint(format!("{count} shortcuts")))
    }

    fn confirm(&mut self, _st: &mut AppState) -> bool {
        true
    }

    fn key(&mut self, _st: &mut AppState, ev: &KeyEvent) -> bool {
        match &ev.key {
            Key::Text(t) if !ev.mods.cmd && !ev.mods.ctrl => self.query.text.push_str(t),
            _ if key_name(ev) == "backspace" => {
                self.query.text.pop();
            }
            _ => return false,
        }
        true
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("shortcuts", open),
        ("shortcuts-search", |st| {
            open(st);
            st.with_dialog::<Shortcuts>(|d, _| d.query.text = "layer".into());
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_commands_tools_and_fixed_keys() {
        let g = groups();
        for name in ["File", "Edit", "Layer", "Tools", "Work on the picture"] {
            assert!(g.iter().any(|g| g.name == name && !g.keys.is_empty()), "{name}");
        }
        assert!(g.iter().flat_map(|g| &g.keys).all(|(a, b)| !a.is_empty() && !b.is_empty()));
    }

    #[test]
    fn the_search_uses_names_keys_and_groups() {
        let g = groups();
        assert_eq!(filter(&g, "quick mask")[0].1[0].1, "Q");
        assert!(filter(&g, "tools brush").iter().all(|(name, _)| *name == "Tools"));
        assert!(filter(&g, "zzzz").is_empty());
    }

    #[test]
    fn letters_go_into_the_search() {
        let mut st = AppState::new(true);
        open(&mut st);
        for c in ["u", "n"] {
            st.with_dialog::<Shortcuts>(|d, st| {
                d.key(st, &KeyEvent { key: Key::Text(c.into()), mods: Default::default() });
            });
        }
        assert_eq!(st.dialog_ref::<Shortcuts>().unwrap().query.text, "un");
        st.cancel_dialog();
        assert!(st.dialog.is_none());
    }

    #[test]
    fn the_keys_with_the_pointer_are_in_the_list_and_can_be_found() {
        let all = groups();
        let found = filter(&all, "transform skew");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "Keys with the pointer");
        // The name and the key of each line fit side by side.
        for (name, key) in POINTER {
            assert!(measure::width(name, 12.0, 450.0) + measure::small(key) + 54.0 < W - 32.0, "{name}");
        }
    }
}
