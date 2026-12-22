//! The script command: one JSON object for each line, one action for each object.

use serde_json::Value;

use crate::el::Kind;
use crate::event::{Key, KeyEvent, Mods};
use crate::layout::Tree;
use crate::runtime::{KeyFn, Runtime};

const FRAME: f64 = 1.0 / 60.0;

/// Finds an element by its key, then by its visible text, then by its help text. A text that is
/// not complete is accepted only if no element has the complete text.
pub(crate) fn find(tree: &Tree, label: &str) -> Option<usize> {
    let content = |i: usize| match &tree.items[i].kind {
        Kind::Text(t) => Some(t.as_str()),
        _ => tree.items[i].help.as_deref(),
    };
    let all = || 0..tree.items.len();
    tree.by_key(label)
        .or_else(|| all().find(|&i| content(i) == Some(label)))
        .or_else(|| all().find(|&i| content(i).is_some_and(|t| t.contains(label))))
}

fn position<S>(rt: &Runtime<S>, step: &Value, name: &str) -> Result<(f32, f32), String> {
    let target = &step[name];
    if let Some(p) = point(target) {
        return Ok(p);
    }
    let label = target.as_str().ok_or_else(|| format!("`{name}` needs a label or [x, y]"))?;
    let index = find(&rt.core.tree, label).ok_or_else(|| format!("no element with the key or the text `{label}`"))?;
    let rect = rt.core.tree.items[index].rect;
    // `at` is a position from the top left corner of the element. The default is its center.
    Ok(point(&step["at"]).map_or(rect.center(), |(x, y)| (rect.x + x, rect.y + y)))
}

fn point(value: &Value) -> Option<(f32, f32)> {
    let list = value.as_array().filter(|l| l.len() == 2)?;
    Some((list[0].as_f64()? as f32, list[1].as_f64()? as f32))
}

fn key_event(step: &Value) -> Result<KeyEvent, String> {
    let name = step["key"].as_str().ok_or("`key` needs a name or a character")?;
    let has = |m: &str| step["mods"].as_array().is_some_and(|l| l.iter().any(|v| v.as_str() == Some(m)));
    let mods = Mods { shift: has("shift"), alt: has("alt"), cmd: has("cmd"), ctrl: has("ctrl"), logo: has("logo") };
    let key = match name {
        "Escape" => Key::Escape,
        "Enter" => Key::Enter,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Tab" => Key::Tab,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Up" => Key::Up,
        "Down" => Key::Down,
        _ if mods.cmd => Key::Command(name.chars().next().ok_or("`key` is empty")?),
        _ => Key::Text(name.to_string()),
    };
    Ok(KeyEvent { key, mods })
}

/// Performs one step. The result is the name of a picture to write, if the step asks for one.
pub(crate) fn step<S: 'static>(rt: &mut Runtime<S>, on_key: Option<KeyFn<S>>, step: &Value) -> Result<Option<String>, String> {
    let has = |name: &str| !step[name].is_null();
    if has("press") {
        let (x, y) = position(rt, step, "press")?;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    } else if has("hover") {
        let (x, y) = position(rt, step, "hover")?;
        rt.pointer_move(x, y);
    } else if has("drag") {
        let (x, y) = position(rt, step, "drag")?;
        let (dx, dy) = point(&step["by"]).ok_or("`drag` needs \"by\": [dx, dy]")?;
        let count = step["steps"].as_u64().unwrap_or(8).max(1);
        rt.pointer_down(x, y);
        for i in 1..=count {
            rt.frame(FRAME);
            let t = i as f32 / count as f32;
            rt.pointer_move(x + dx * t, y + dy * t);
        }
        if step["cancel"].as_bool() == Some(true) {
            rt.cancel_drag();
        } else {
            rt.pointer_up(x + dx, y + dy);
        }
    } else if has("wheel") {
        let (x, y) = position(rt, step, "wheel")?;
        // A positive number in a script shows what is below.
        rt.turn_wheel(x, y, -step["dy"].as_f64().ok_or("`wheel` needs \"dy\"")? as f32);
    } else if has("key") {
        rt.key(&key_event(step)?, on_key);
    } else if has("type") {
        for c in step["type"].as_str().ok_or("`type` needs a text")?.chars() {
            rt.key(&KeyEvent { key: Key::Text(c.to_string()), mods: Mods::default() }, on_key);
            rt.frame(FRAME);
        }
    } else if has("wait") {
        let frames = (step["wait"].as_f64().ok_or("`wait` needs seconds")? / FRAME).ceil() as usize;
        for _ in 0..frames {
            rt.frame(FRAME);
        }
    } else if has("file") {
        rt.core.files.push_back(step["file"].as_str().ok_or("`file` needs a path")?.into());
    } else if !has("shot") {
        return Err("no known action".into());
    }
    rt.frame(FRAME);
    Ok(step["shot"].as_str().map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::el::{col, el, kit_seam, row, text};
    use crate::event::{Drag, Phase, TextEdit};
    use crate::runtime::Env;

    #[derive(Default)]
    struct State {
        log: Vec<String>,
        field: TextEdit,
    }

    fn run(lines: &[&str]) -> (Runtime<State>, Vec<String>) {
        let view = |_: &State, _: &mut crate::Cx<State>| {
            col()
                .w_full()
                .h_full()
                .child(row().key("save").size(60.0, 20.0).hit().on_press(|s: &mut State| s.log.push("save".into())).child(text("Save file")))
                .child(el().key("pad").size(60.0, 60.0).hit().on_drag(|s: &mut State, d: &mut Drag, _| {
                    if d.phase == Phase::Up {
                        s.log.push(format!("{} {} {}", d.x, d.y, d.cancelled()));
                    }
                }))
                .child(kit_seam::bind_edit(el().key("field").size(100.0, 20.0).hit(), |s: &mut State| &mut s.field))
        };
        let on_key: KeyFn<State> = |s, e, _| {
            s.log.push(format!("{:?} {}", e.key, e.mods.shift));
            true
        };
        let mut rt = Runtime::new(State::default(), view, (200.0, 200.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let shots = lines.iter().filter_map(|l| step(&mut rt, Some(on_key), &serde_json::from_str(l).unwrap()).unwrap()).collect();
        (rt, shots)
    }

    #[test]
    fn a_script_presses_drags_types_and_asks_for_pictures() {
        let (rt, shots) = run(&[
            r#"{"press": "Save", "shot": "after"}"#,
            r#"{"drag": "pad", "at": [10, 10], "by": [20, 5]}"#,
            r#"{"drag": "pad", "at": [10, 10], "by": [4, 4], "cancel": true}"#,
            r#"{"press": "field"}"#,
            r#"{"type": "abc"}"#,
            r#"{"key": "Backspace"}"#,
            r#"{"key": "x", "mods": ["cmd", "shift"]}"#,
        ]);
        assert_eq!(rt.state.log, ["save", "30 15 false", "14 14 true", "Command('x') true"]);
        assert_eq!(rt.state.field.text, "ab");
        assert_eq!(shots, ["after"]);
    }

    #[test]
    fn a_wrong_step_gives_an_error_with_the_label() {
        let (mut rt, _) = run(&[]);
        let error = step(&mut rt, None, &serde_json::json!({"press": "nothing"})).unwrap_err();
        assert!(error.contains("nothing"));
        assert!(step(&mut rt, None, &serde_json::json!({"jump": 1})).is_err());
    }

    #[test]
    fn waiting_adds_the_time_of_the_frames() {
        let (rt, _) = run(&[r#"{"wait": 0.5}"#]);
        assert!((rt.core.clock - 0.5).abs() < 0.04, "{}", rt.core.clock);
    }
}
