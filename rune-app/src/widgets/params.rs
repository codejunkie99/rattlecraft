//! Controls for the parameters that a command or a filter describes.
//!
//! The caller gives the descriptions and the present values, and gets each change as a key and a JSON value. So a new
//! command needs no code in the interface.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec, Unit, parse_color};
use rune::{Color, El, Tx, col, el, row};
use rune_kit::TextInput;
use serde_json::{Map, Value, json};

use crate::app::AppState;
use crate::dialogs::color_picker;
use crate::ui::kit::Button;
use crate::ui::tokens::{rgb, size};
use crate::ui::{Edit, Num, Ui, measure};

/// The space between two controls.
pub const GAP: f32 = 6.0;
const LABEL_H: f32 = 18.0;
const BROWSE_W: f32 = 76.0;

/// The default values of all parameters. A file has no default value.
pub fn defaults(specs: &[ParamSpec]) -> Map<String, Value> {
    specs.iter().filter(|s| !matches!(s.kind, ParamKind::File { .. })).map(|s| (s.key.to_string(), s.default_json())).collect()
}

/// A change that is a complete gesture.
pub fn once(st: &mut AppState, key: &str, v: Value, set: &impl Fn(&mut AppState, &str, Value, Edit)) {
    set(st, key, v.clone(), Edit::Begin);
    set(st, key, v.clone(), Edit::Change);
    set(st, key, v, Edit::End);
}

/// The text of an option: `perChannel` becomes "Per channel". A name that has a space or starts with a capital stays.
pub fn option_label(id: &str) -> String {
    if id.contains(' ') || id.chars().next().is_none_or(|c| !c.is_lowercase()) {
        return id.to_string();
    }
    let mut out = String::with_capacity(id.len() + 4);
    for (i, c) in id.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c == '_' || c == '-' {
            out.push(' ');
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// "Reds: hue" belongs to the group "Reds" and has the short name "Hue".
fn split_label(label: &'static str) -> (Option<&'static str>, String) {
    match label.split_once(": ") {
        Some((group, name)) => {
            let mut c = name.chars();
            let first: String = c.next().into_iter().flat_map(char::to_uppercase).collect();
            (Some(group), first + c.as_str())
        }
        None => (None, label.to_string()),
    }
}

/// The groups in the order of their first parameter.
pub fn groups(specs: &[ParamSpec]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for g in specs.iter().filter_map(|s| split_label(s.label).0) {
        if !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

pub fn unit(u: Unit) -> &'static str {
    match u {
        Unit::None => "",
        Unit::Pixels => "px",
        Unit::Percent => "%",
        Unit::Degrees => "°",
    }
}

/// The number of a parameter, with a step and a slider curve that fit its range.
pub fn num(spec: &ParamSpec, v: f32) -> Num {
    let (n, max, span) = match spec.kind {
        ParamKind::Int { min, max, .. } => (Num::new(v, min as f32, max as f32, unit(spec.unit)), max as f32, max as f32 - min as f32),
        ParamKind::Float { min, max, .. } => {
            let span = max - min;
            let n = Num::new(v, min, max, unit(spec.unit));
            let n = if span <= 2.0 {
                n.step(0.01, 3)
            } else if span <= 50.0 {
                n.step(0.1, 2)
            } else {
                n.step(1.0, 1)
            };
            (n, max, span)
        }
        _ => (Num::new(v, 0.0, 1.0, ""), 1.0, 1.0),
    };
    // Lengths in pixels need fine control of small values.
    if n.min >= 0.0 && max >= 200.0 && span >= 200.0 && spec.unit == Unit::Pixels { n.curve(3.0) } else { n }
}

fn number(v: Option<&Value>, default: f32) -> f32 {
    v.and_then(Value::as_f64).map_or(default, |v| v as f32)
}

/// A 32-bit number such as 0.1 has many digits in 64 bits. Four digits are enough.
pub fn short(v: f32) -> Value {
    json!((v as f64 * 1e4).round() / 1e4)
}

pub fn color_of(c: Rgba8) -> Color {
    rgb(c.r, c.g, c.b)
}

fn is_segmented(options: &[&str], w: f32) -> bool {
    let widest = options.iter().map(|o| measure::ty(&option_label(o))).fold(0.0, f32::max);
    (2..=4).contains(&options.len()) && (widest + 14.0) * options.len() as f32 + 4.0 <= w
}

/// The space for a control on the right side of its name.
fn beside(name: &str, w: f32) -> f32 {
    (w - measure::ty(name).ceil() - 12.0).min(w * 0.62).floor()
}

enum ChoiceForm {
    Segments { beside: bool, w: f32 },
    List { beside: bool, w: f32 },
}

fn choice_form(name: &str, options: &[&str], w: f32) -> ChoiceForm {
    let side = beside(name, w);
    if is_segmented(options, side) {
        return ChoiceForm::Segments { beside: true, w: side };
    }
    if is_segmented(options, w) {
        return ChoiceForm::Segments { beside: false, w };
    }
    let widest = options.iter().map(|o| measure::ty(&option_label(o)) + 52.0).fold(0.0, f32::max);
    ChoiceForm::List { beside: widest <= side, w: if widest <= side { side } else { w } }
}

/// The height of one control without an open list.
fn control_h(spec: &ParamSpec, w: f32) -> f32 {
    match spec.kind {
        ParamKind::Int { .. } | ParamKind::Float { .. } => size::ROW_H,
        ParamKind::Bool { .. } | ParamKind::Color { .. } => 32.0,
        ParamKind::Choice { options, .. } => match choice_form(&split_label(spec.label).1, options, w) {
            ChoiceForm::Segments { beside: true, .. } | ChoiceForm::List { beside: true, .. } => 32.0,
            ChoiceForm::Segments { .. } => LABEL_H + 4.0 + 26.0,
            ChoiceForm::List { .. } => LABEL_H + 4.0 + size::FIELD_H,
        },
        ParamKind::Text { .. } | ParamKind::File { .. } => LABEL_H + 4.0 + size::BUTTON_H,
    }
}

/// The height of [`controls`] with all lists closed. A dialog uses it for its own height.
pub fn height(specs: &[ParamSpec], w: f32) -> f32 {
    let rows = |group: Option<&str>| specs.iter().filter(|s| split_label(s.label).0 == group).map(|s| control_h(s, w) + GAP).sum::<f32>();
    let groups = groups(specs);
    let most = groups.iter().map(|g| rows(Some(g))).fold(0.0, f32::max);
    let selector = if groups.is_empty() { 0.0 } else { 32.0 + GAP };
    (rows(None) + selector + most - GAP).max(0.0)
}

/// All controls of a list of parameters. Parameters with the label "Group: name" are behind a choice of the group.
pub fn controls(
    ui: &Ui,
    prefix: &str,
    specs: &[ParamSpec],
    values: &Value,
    w: f32,
    set: impl Fn(&mut AppState, &str, Value, Edit) + Clone + 'static,
) -> El {
    let mut out = col().w(w).gap(GAP);
    for s in specs.iter().filter(|s| split_label(s.label).0.is_none()) {
        out = out.child(control(ui, prefix, s, values, w, set.clone()));
    }
    let names = groups(specs);
    if !names.is_empty() {
        let now = group_index(ui.s, prefix, names.len());
        out = out.child(group_choice(ui, prefix, &names, now, w));
        for s in specs.iter().filter(|s| split_label(s.label).0 == Some(names[now])) {
            out = out.child(control(ui, prefix, s, values, w, set.clone()));
        }
    }
    out
}

/// The group that a person selected last for these controls.
pub fn group_index(st: &AppState, prefix: &str, count: usize) -> usize {
    st.panels.properties.groups.get(prefix).copied().unwrap_or(0).min(count.saturating_sub(1))
}

/// A choice between groups of controls, for example color channels. It changes only the view.
pub fn group_choice(ui: &Ui, prefix: &str, names: &[&str], now: usize, w: f32) -> El {
    let key = format!("{prefix}-group");
    let store = prefix.to_string();
    let pick = move |st: &mut AppState, i: usize| {
        st.commit_typing();
        st.panels.properties.groups.insert(store.clone(), i);
        st.panels.properties.point = None;
    };
    if is_segmented(names, w) {
        return ui.segmented(&key, names, now, w, pick);
    }
    let options: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    ui.select_inline(&key, &options, Some(now), w, pick)
}

/// One control.
pub fn control(
    ui: &Ui,
    prefix: &str,
    spec: &ParamSpec,
    values: &Value,
    w: f32,
    set: impl Fn(&mut AppState, &str, Value, Edit) + Clone + 'static,
) -> El {
    let key = spec.key;
    let id = format!("{prefix}-{key}");
    let name = split_label(spec.label).1;
    let value = values.get(key).filter(|v| !v.is_null());
    match spec.kind {
        ParamKind::Int { default, .. } => {
            let n = num(spec, number(value, default as f32));
            ui.slider(&id, &name, n, default as f32, w, move |st, v, e| set(st, key, json!(v.round() as i64), e))
        }
        ParamKind::Float { default, .. } => {
            let n = num(spec, number(value, default));
            ui.slider(&id, &name, n, default, w, move |st, v, e| set(st, key, short(v), e))
        }
        ParamKind::Bool { default } => {
            let on = value.and_then(Value::as_bool).unwrap_or(default);
            ui.switch_row(id, &name, on, move |st, on| once(st, key, json!(on), &set))
        }
        ParamKind::Choice { options, default } => {
            let now = value.and_then(Value::as_str).and_then(|v| options.iter().position(|o| o.eq_ignore_ascii_case(v))).unwrap_or(default);
            let pick = move |st: &mut AppState, i: usize| {
                if let Some(o) = options.get(i) {
                    once(st, key, json!(o), &set);
                }
            };
            choice(ui, &id, &name, options, now, w, pick)
        }
        ParamKind::Color { default } => {
            let [r, g, b] = default;
            let now = value.and_then(parse_color).unwrap_or(Rgba8::new(r, g, b, 255));
            color_row(ui, &id, &name, now, move |st, c, e| set(st, key, json!([c.r, c.g, c.b]), e))
        }
        ParamKind::Text { default } => {
            let now = value.and_then(Value::as_str).unwrap_or(default).to_string();
            stacked(ui, &name, w, text_field(ui, &id, &now, "Type a text", w, move |st, v| once(st, key, json!(v), &set)))
        }
        ParamKind::File { save, .. } => {
            let now = value.and_then(Value::as_str).unwrap_or("").to_string();
            let (typed, picked) = (set.clone(), set);
            // The dialog of the system can only select a file that exists. A new file needs a typed name.
            let field_w = if save { w } else { w - BROWSE_W - 8.0 };
            let hint = if save { "Type a file name" } else { "No file" };
            let field = text_field(ui, &id, &now, hint, field_w, move |st, v| once(st, key, json!(v), &typed));
            let mut line = row().w(w).h(size::BUTTON_H).gap(8.0).items_center().child(field);
            if !save {
                line = line.child(ui.btn(format!("{id}-browse"), "Browse…", Button::Secondary).w(BROWSE_W).on_press(
                    move |st: &mut AppState, tx: &mut Tx| {
                        let set = picked.clone();
                        st.pick_file(move |st, path| once(st, key, json!(path.display().to_string()), &set));
                        st.flush(tx);
                    },
                ));
            }
            stacked(ui, &name, w, line)
        }
    }
}

fn stacked(ui: &Ui, name: &str, w: f32, control: El) -> El {
    col().w(w).gap(4.0).child(row().h(LABEL_H).items_center().child(ui.label2(name))).child(control)
}

/// A choice with its name. Two to four short options are side by side, other options are in a list.
pub fn choice(ui: &Ui, id: &str, name: &str, options: &[&str], now: usize, w: f32, pick: impl Fn(&mut AppState, usize) + Clone + 'static) -> El {
    let labels: Vec<String> = options.iter().map(|o| option_label(o)).collect();
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    match choice_form(name, options, w) {
        ChoiceForm::Segments { beside: true, w: side } => ui.prop_row(name, ui.segmented(id, &refs, now, side, pick)),
        ChoiceForm::Segments { .. } => stacked(ui, name, w, ui.segmented(id, &refs, now, w, pick)),
        // The list opens below its field and moves the rest down, so the row has no fixed height.
        ChoiceForm::List { beside: true, w: side } => row()
            .w(w)
            .py(4.0)
            .justify_between()
            .child(row().h(size::FIELD_H).items_center().child(ui.label2(name)))
            .child(ui.select_inline(id, &labels, Some(now), side, pick)),
        ChoiceForm::List { .. } => stacked(ui, name, w, ui.select_inline(id, &labels, Some(now), w, pick)),
    }
}

/// A name and a color field. A press opens the color picker.
pub fn color_row(ui: &Ui, id: &str, name: &str, now: Rgba8, set: impl Fn(&mut AppState, Rgba8, Edit) + Clone + 'static) -> El {
    let title = name.to_string();
    let field = row().gap(8.0).items_center().child(ui.hint(format!("#{:02X}{:02X}{:02X}", now.r, now.g, now.b))).child(ui.swatch(
        format!("{id}-swatch"),
        color_of(now),
        24.0,
    ));
    row()
        .key(id.to_string())
        .role("button")
        .help(format!("Change the color: {name}"))
        .w_full()
        .h(32.0)
        .items_center()
        .justify_between()
        .hit()
        .on_press(move |st: &mut AppState| {
            let set = set.clone();
            color_picker::pick(st, &title, now, move |st, c, e| set(st, c, e));
        })
        .child(ui.label2(name))
        .child(field)
}

/// A field with one line of text. A press changes it into an input. The Enter key and a press on another control use
/// the typed text.
pub fn text_field(ui: &Ui, id: &str, now: &str, empty: &str, w: f32, set: impl Fn(&mut AppState, &str) + Clone + 'static) -> El {
    let t = ui.t;
    if ui.is_typing(id) {
        return el().w(w).child(
            TextInput::new(&ui.s.controls.typing_edit.0)
                .placeholder(empty)
                .on_edit(|st: &mut AppState| &mut st.controls.typing_edit.0)
                .build(ui.kit)
                .w(w)
                .key("typing-input"),
        );
    }
    let (shown, color) = if now.is_empty() { (empty.to_string(), t.text3) } else { (measure::fit_middle(now, w - 18.0, 12.0, 450.0), t.text) };
    let (key, start) = (id.to_string(), now.to_string());
    row()
        .key(id.to_string())
        .role("textbox")
        .w(w)
        .h(size::BUTTON_H)
        .px(8.0)
        .radius(size::R_FIELD)
        .items_center()
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .on_press(move |st: &mut AppState| {
            let set = set.clone();
            st.begin_typing(&key, &start, move |st, v| set(st, v.trim()));
        })
        .child(ui.text(shown, crate::ui::tokens::TY, color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_readable() {
        assert_eq!(option_label("perChannel"), "Per channel");
        assert_eq!(option_label("natural"), "Natural");
        assert_eq!(option_label("Warming Filter (85)"), "Warming Filter (85)");
        assert_eq!(option_label("wrap-around"), "Wrap around");
        assert_eq!(option_label(""), "");
        assert_eq!(split_label("Reds: falloff start"), (Some("Reds"), "Falloff start".to_string()));
    }

    #[test]
    fn a_number_has_a_step_that_fits_its_range() {
        let radius = num(&ParamSpec::float("r", "Radius", Unit::Pixels, 0.1, 1000.0, 4.0), 4.0);
        assert!(radius.curve > 1.0 && radius.position() > 0.1, "small radii need space on the slider");
        let offset = num(&ParamSpec::float("o", "Offset", Unit::None, -0.5, 0.5, 0.0), 0.0);
        assert_eq!((offset.decimals, offset.signed), (3, true));
        let count = num(&ParamSpec::int("n", "Count", Unit::None, 2, 255, 4), 4.0);
        assert_eq!((count.curve, count.decimals), (1.0, 0));
    }

    #[test]
    fn groups_keep_their_order_and_the_height_counts_only_one_group() {
        const S: &[ParamSpec] = &[
            ParamSpec::int("hue", "Hue", Unit::Degrees, -180, 180, 0),
            ParamSpec::int("redsHue", "Reds: hue", Unit::Degrees, -180, 180, 0),
            ParamSpec::int("bluesHue", "Blues: hue", Unit::Degrees, -180, 180, 0),
        ];
        assert_eq!(groups(S), ["Reds", "Blues"]);
        assert_eq!(height(S, 263.0), size::ROW_H * 2.0 + 32.0 + 2.0 * GAP);
        assert_eq!(height(&[], 263.0), 0.0);
    }
}
