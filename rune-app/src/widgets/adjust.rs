//! The editors of the adjustments: one for each type, for a layer and for a picture.
//!
//! An editor gets the complete parameters and gives each change as a function that changes them. The caller decides if
//! the parameters belong to a layer or to a dialog.

use std::rc::Rc;
use std::sync::Arc;

use rattlecraft_engine::doc::{Layer, LayerKind};
use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::studio5::adjust::auto::{self, AutoMode, AutoOptions, Histogram};
use rattlecraft_engine::studio5::adjust::curve::Curve;
use rattlecraft_engine::studio5::adjust::fields::{self, Options};
use rattlecraft_engine::studio5::adjust::model::{Adjustment, ChannelMixer, LevelsChannel, TYPES};
use rattlecraft_engine::studio5::adjust::{layers as commands, presets, tone};
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec};
use rune::{Color, El, Pixels, col, row};
use serde_json::{Value, json};

use super::params::{self, GAP};
use super::{curve, gradient, levels};
use crate::app::AppState;
use crate::ui::kit::Button;
use crate::ui::tokens::{rgb, size};
use crate::ui::{Edit, Num, Ui};

/// The complete parameters of one adjustment.
pub type Model = Adjustment;
/// A change of the parameters.
pub type Change = Box<dyn FnOnce(&mut Model)>;

const CHANNELS: [&str; 4] = ["RGB", "Red", "Green", "Blue"];
const AUTO: [(&str, AutoMode); 4] = [
    ("Enhance brightness and contrast", AutoMode::BrightnessContrast),
    ("Enhance contrast", AutoMode::Monochromatic),
    ("Enhance each channel", AutoMode::PerChannel),
    ("Find dark and light colors", AutoMode::DarkLight),
];

pub fn new(kind: &str) -> Option<Model> {
    Model::new(kind)
}

/// The type of an `image.adjustments.*` command. A type without parameters has no window.
pub fn kind_of_command(id: &str) -> Option<&'static str> {
    let name = id.strip_prefix("image.adjustments.")?;
    TYPES.iter().map(|t| t.0).find(|k| *k == name && *k != "invert")
}

/// The parameters for the command that changes the pixels directly.
pub fn command_params(m: &Model) -> Value {
    json!({ "model": m.to_json(), "direct": true })
}

pub fn from_command_params(v: &Value) -> Option<Model> {
    Model::from_json(v.get("model")?).ok()
}

/// Sets one flat parameter. A value that the engine does not accept changes nothing.
pub fn set_value(m: &mut Model, key: &str, v: Value) -> bool {
    fields::apply(m, &json!({ key: v }), &IoPolicy::unrestricted(), Options::default()).is_ok()
}

// ---- Layers ----

/// The parameters of an adjustment layer.
pub fn of_layer(st: &AppState, l: &Layer) -> Arc<Model> {
    st.session().v5.adjust.model(l)
}

/// Changes the parameters of the active layer. One gesture is one undo step.
pub fn edit_layer(st: &mut AppState, phase: Edit, change: Change) {
    let Some(l) = st.active_layer().filter(|l| l.kind == LayerKind::Adjustment) else {
        return;
    };
    if l.flags.locked_all {
        if phase == Edit::Begin {
            st.error("The layer is locked. Unlock it in the Layers panel to change it.");
        }
        return;
    }
    let old = of_layer(st, l);
    let mut next = (*old).clone();
    if phase != Edit::Begin {
        change(&mut next);
    }
    let changed = next != *old && next.validate().is_ok();
    st.edit(&format!("Edit {}", next.label()), phase, changed, move |s| {
        let i = s.active_layer_idx();
        if let Some(l) = s.doc.layers.get_mut(i) {
            s.v5.adjust.set_model(l, next, false);
        }
    });
}

/// The tones below an adjustment layer. The result stays until another part of the document changes, because a drag in
/// the editor does not change what is below the layer.
pub fn layer_histogram(st: &AppState, l: &Layer) -> Option<Rc<Histogram>> {
    let s = st.session();
    let other = s.past.iter().map(|p| p.label.as_str()).filter(|n| !n.starts_with("Edit ")).collect::<Vec<_>>();
    let mut key = format!("{} {} {} {}", st.active, l.id, other.len(), s.future.len());
    key.push_str(other.last().unwrap_or(&""));
    let mut cache = st.panels.properties.histogram.borrow_mut();
    if let Some((k, h)) = cache.as_ref()
        && *k == key
    {
        return Some(h.clone());
    }
    let index = s.doc.find_layer_index(l.id)?;
    let h = Rc::new(commands::input_histogram(s, index));
    *cache = Some((key, h.clone()));
    Some(h)
}

// ---- Editors ----

/// Pictures for the tracks of sliders.
fn strip(color: impl Fn(f32) -> [f32; 3]) -> Pixels {
    const N: usize = 48;
    let px = (0..N).flat_map(|i| {
        let c = color(i as f32 / (N - 1) as f32).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        [c[0], c[1], c[2], 255]
    });
    Pixels::from_rgba(N as u32, 1, px.collect())
}

fn blend(a: [f32; 3], b: [f32; 3]) -> impl Fn(f32) -> [f32; 3] {
    move |t| tone::lerp3(a, b, t)
}

const RANGE_KEYS: [&str; 6] = ["reds", "yellows", "greens", "cyans", "blues", "magentas"];

/// The color strip of a slider, if a color says more than a gray track.
fn strip_for(kind: &str, key: &str, m: &Model) -> Option<Pixels> {
    let range = RANGE_KEYS.iter().position(|r| key.starts_with(r)).map(|i| i as f32 * 60.0);
    Some(match kind {
        "hueSaturation" => {
            let hue = match m {
                Model::HueSaturation(h) if h.colorize => h.colorize_hue as f32,
                _ => range.unwrap_or(0.0),
            };
            match key {
                "colorizeHue" => strip(|t| tone::hsl_to_rgb(t * 360.0, 0.75, 0.55)),
                k if k == "hue" || k.ends_with("Hue") => strip(move |t| tone::hsl_to_rgb(hue + (t - 0.5) * 360.0, 0.75, 0.55)),
                k if k.to_lowercase().ends_with("saturation") => strip(move |t| tone::hsl_to_rgb(hue, t * 0.9, 0.5)),
                k if k.to_lowercase().ends_with("lightness") => strip(|t| [t; 3]),
                _ => return None,
            }
        }
        "colorBalance" => {
            let (a, b) = match key {
                k if k.ends_with("CyanRed") => ([0.15, 0.72, 0.75], [0.86, 0.25, 0.22]),
                k if k.ends_with("MagentaGreen") => ([0.80, 0.27, 0.68], [0.25, 0.68, 0.30]),
                k if k.ends_with("YellowBlue") => ([0.86, 0.76, 0.22], [0.24, 0.38, 0.86]),
                _ => return None,
            };
            strip(blend(a, b))
        }
        "blackAndWhite" => {
            let hue = range?;
            strip(move |t| tone::hsl_to_rgb(hue, 0.7, 0.12 + t * 0.7))
        }
        "channelMixer" => {
            let c = match key {
                k if k.ends_with("Red") => [0.88, 0.25, 0.22],
                k if k.ends_with("Green") => [0.25, 0.70, 0.32],
                k if k.ends_with("Blue") => [0.26, 0.42, 0.90],
                _ => return None,
            };
            strip(blend([0.05; 3], c))
        }
        "selectiveColor" => {
            let (a, b) = match key {
                k if k.ends_with("Cyan") => ([0.86, 0.25, 0.22], [0.12, 0.68, 0.80]),
                k if k.ends_with("Magenta") => ([0.25, 0.68, 0.30], [0.84, 0.22, 0.60]),
                k if k.ends_with("Yellow") => ([0.24, 0.38, 0.86], [0.92, 0.80, 0.20]),
                k if k.ends_with("Black") => ([0.95; 3], [0.06; 3]),
                _ => return None,
            };
            strip(blend(a, b))
        }
        _ => return None,
    })
}

/// The controls of the flat parameters of one type.
struct Fields<'e, 'a, F> {
    ui: &'e Ui<'a>,
    prefix: &'e str,
    m: &'e Model,
    values: Value,
    w: f32,
    set: F,
}

impl<F: Fn(&mut AppState, Edit, Change) + Clone + 'static> Fields<'_, '_, F> {
    fn spec(&self, key: &str) -> Option<&'static ParamSpec> {
        fields::specs(self.m.key()).iter().find(|s| s.key == key)
    }

    fn by_key(&self) -> impl Fn(&mut AppState, &str, Value, Edit) + Clone + 'static {
        let set = self.set.clone();
        move |st, key, v, phase| {
            let key = key.to_string();
            set(
                st,
                phase,
                Box::new(move |m| {
                    set_value(m, &key, v);
                }),
            )
        }
    }

    fn one(&self, spec: &ParamSpec) -> El {
        let (kind, key) = (self.m.key(), spec.key);
        if let (ParamKind::Int { default, .. }, Some(px)) = (spec.kind, strip_for(kind, key, self.m)) {
            let v = self.values.get(key).and_then(Value::as_f64).unwrap_or(default as f64) as f32;
            let name = spec.label.split_once(": ").map_or(spec.label, |s| s.1);
            let set = self.by_key();
            return self.ui.slider_on(
                &format!("{}-{key}", self.prefix),
                &sentence(name),
                params::num(spec, v),
                default as f32,
                self.w,
                &px,
                move |st, v, e| set(st, key, json!(v.round() as i64), e),
            );
        }
        params::control(self.ui, self.prefix, spec, &self.values, self.w, self.by_key())
    }

    /// The controls of the parameters in `keys`.
    fn list(&self, mut out: El, keys: impl IntoIterator<Item = String>) -> El {
        for k in keys {
            if let Some(s) = self.spec(&k) {
                out = out.child(self.one(s));
            }
        }
        out
    }
}

fn sentence(name: &str) -> String {
    let mut c = name.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn keys(prefix: &str, names: &[&str]) -> Vec<String> {
    names.iter().map(|n| format!("{prefix}{n}")).collect()
}

/// The color of a channel in a graph.
fn tint(ui: &Ui, channel: usize) -> Color {
    match (channel, ui.t.dark) {
        (1, true) => rgb(240, 98, 92),
        (1, false) => rgb(196, 48, 44),
        (2, true) => rgb(92, 196, 112),
        (2, false) => rgb(32, 128, 56),
        (3, true) => rgb(104, 150, 255),
        (3, false) => rgb(40, 88, 208),
        _ => ui.t.text2,
    }
}

fn has_presets(st: &AppState, kind: &str) -> bool {
    !presets::names(kind).is_empty() || st.session().v5.adjust.presets.iter().any(|p| p.model.key() == kind)
}

/// Presets of the program and of the person, and the automatic settings.
fn preset_row(
    ui: &Ui,
    prefix: &str,
    m: &Model,
    w: f32,
    histogram: Option<&Rc<Histogram>>,
    set: impl Fn(&mut AppState, Edit, Change) + Clone + 'static,
) -> Option<El> {
    let kind = m.key();
    let own = &ui.s.session().v5.adjust.presets;
    let mut models: Vec<(String, Model)> = vec![("Default".into(), Model::new(kind)?)];
    models.extend(presets::names(kind).into_iter().filter_map(|n| Some((n.to_string(), presets::builtin(kind, n)?))));
    models.extend(own.iter().filter(|p| p.model.key() == kind).map(|p| (p.name.clone(), p.model.clone())));
    let presets = models.len();
    let auto_histogram = histogram.filter(|_| matches!(m, Model::Levels(_) | Model::Curves(_) | Model::BrightnessContrast(_)));
    if presets == 1 && auto_histogram.is_none() {
        return None;
    }
    let mut out = row().w(w).gap(8.0);
    let auto_w = if auto_histogram.is_some() { Ui::btn_w("Auto") } else { 0.0 };
    if presets > 1 {
        let mut names: Vec<String> = models.iter().map(|p| p.0.clone()).collect();
        let now = models.iter().position(|p| p.1 == *m);
        if now.is_none() {
            // The name of the present state is not a preset, so it is the last entry and changes nothing.
            names.push("Custom".into());
        }
        let shown = now.unwrap_or(names.len() - 1);
        let set = set.clone();
        let list_w = if auto_w > 0.0 { w - auto_w - 8.0 } else { w };
        out = out.child(ui.select_inline(&format!("{prefix}-preset"), &names, Some(shown), list_w, move |st, i| {
            if let Some((_, model)) = models.get(i) {
                st.panels.properties.point = None;
                whole(st, &set, model.clone());
            }
        }));
    } else {
        out = out.child(ui.spacer());
    }
    if let Some(h) = auto_histogram {
        let key = format!("{prefix}-auto");
        if matches!(m, Model::BrightnessContrast(_)) {
            let (h, set) = (h.clone(), set.clone());
            out = out.child(ui.btn(key, "Auto", Button::Secondary).h(size::FIELD_H).help("Find the values from the tones of the picture").on_press(
                move |st: &mut AppState| {
                    whole(st, &set, Model::BrightnessContrast(auto::brightness_contrast(&h)));
                },
            ));
        } else {
            let open = ui.is_open(&key);
            let toggle = key.clone();
            out = out.child(
                ui.btn_look(key.clone(), "Auto", Button::Secondary, crate::ui::Look::on(open))
                    .h(size::FIELD_H)
                    .help("Find the values from the tones of the picture")
                    .on_press(move |st: &mut AppState| {
                        let open = st.controls.open_select.as_deref() == Some(toggle.as_str());
                        st.controls.open_select = (!open).then(|| toggle.clone());
                    }),
            );
            if open {
                let mut list = col().w(w).padding(5.0).radius(size::R_BUTTON).fill(ui.t.control);
                for (i, (name, mode)) in AUTO.iter().enumerate() {
                    let (h, set, curves, mode) = (h.clone(), set.clone(), matches!(m, Model::Curves(_)), *mode);
                    list = list.child(ui.check_row(format!("{key}-{i}"), name, false, w - 10.0).on_press(move |st: &mut AppState| {
                        st.controls.open_select = None;
                        st.panels.properties.point = None;
                        let l = auto::levels(
                            &h,
                            AutoOptions { mode, clip_shadows: 0.1, clip_highlights: 0.1, snap_midtones: mode == AutoMode::DarkLight },
                        );
                        whole(st, &set, if curves { Model::Curves(auto::curves(&l)) } else { Model::Levels(l) });
                    }));
                }
                return Some(col().w(w).gap(4.0).child(out).child(list));
            }
        }
    }
    Some(out)
}

/// Replaces all parameters in one step.
fn whole(st: &mut AppState, set: &impl Fn(&mut AppState, Edit, Change), model: Model) {
    for phase in [Edit::Begin, Edit::Change, Edit::End] {
        let model = model.clone();
        set(st, phase, Box::new(move |m| *m = model));
    }
}

/// The editor of an adjustment. `histogram` has the tones of the picture before the adjustment.
pub fn editor(
    ui: &Ui,
    prefix: &str,
    m: &Model,
    w: f32,
    histogram: Option<Rc<Histogram>>,
    set: impl Fn(&mut AppState, Edit, Change) + Clone + 'static,
) -> El {
    let kind = m.key();
    let group_key = format!("{prefix}-{kind}");
    let f = Fields { ui, prefix, m, values: Value::Object(fields::flat(m)), w, set: set.clone() };
    let mut out = col().w(w).gap(GAP);
    if let Some(p) = preset_row(ui, prefix, m, w, histogram.as_ref(), set.clone()) {
        out = out.child(p).child(ui.gap(2.0));
    }
    let channel = |count: usize| params::group_index(ui.s, &group_key, count);
    match m {
        Model::Levels(l) => {
            let c = channel(4);
            let counts = histogram.as_ref().map(|h| h.counts[c].as_slice());
            out.child(params::group_choice(ui, &group_key, &CHANNELS, c, w)).child(ui.gap(2.0)).child(levels::view(
                ui,
                &format!("{prefix}-levels"),
                l.channels[c],
                counts,
                tint(ui, c),
                w,
                move |st, next: LevelsChannel, phase| {
                    set(
                        st,
                        phase,
                        Box::new(move |m| {
                            if let Model::Levels(l) = m {
                                l.channels[c] = next;
                            }
                        }),
                    )
                },
            ))
        }
        Model::Curves(v) => {
            let c = channel(4);
            let counts = histogram.as_ref().map(|h| h.counts[c].as_slice());
            let editor = curve::view(
                ui,
                &format!("{prefix}-curve"),
                &v.channels[c],
                v.interpolation,
                counts,
                tint(ui, c),
                w,
                move |st, next: Curve, phase| {
                    set(
                        st,
                        phase,
                        Box::new(move |m| {
                            if let Model::Curves(v) = m {
                                v.channels[c] = next;
                            }
                        }),
                    )
                },
            );
            let out = out.child(params::group_choice(ui, &group_key, &CHANNELS, c, w)).child(ui.gap(2.0)).child(editor);
            f.list(out, keys("", &["interpolation"]))
        }
        Model::HueSaturation(h) => {
            let out = f.list(out, keys("", &["colorize"]));
            if h.colorize {
                return f.list(out, keys("colorize", &["Hue", "Saturation", "Lightness"]));
            }
            let names = ["Master", "Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas"];
            let c = channel(names.len());
            let out = out.child(params::group_choice(ui, &group_key, &names, c, w));
            if c == 0 {
                return f.list(out, keys("", &["hue", "saturation", "lightness"]));
            }
            let key = RANGE_KEYS[c - 1];
            let out = f.list(out, keys(key, &["Hue", "Saturation", "Lightness"]));
            out.child(hue_bounds(&f, key, h.ranges[c - 1].bounds))
        }
        Model::ColorBalance(_) => {
            let names = ["Shadows", "Midtones", "Highlights"];
            // Midtones are the usual start.
            let c = ui.s.panels.properties.groups.get(&group_key).copied().unwrap_or(1).min(2);
            let out = out.child(params::group_choice(ui, &group_key, &names, c, w)).child(ui.gap(2.0));
            let out = f.list(out, keys(["shadows", "midtones", "highlights"][c], &["CyanRed", "MagentaGreen", "YellowBlue"]));
            f.list(out, keys("", &["preserveLuminosity"]))
        }
        Model::BlackAndWhite(b) => {
            let out = f.list(out, keys("", &["reds", "yellows", "greens", "cyans", "blues", "magentas", "tint"]));
            if b.tint { f.list(out, keys("", &["tintColor"])) } else { out }
        }
        Model::ChannelMixer(v) => {
            let out = f.list(out, keys("", &["monochrome"]));
            let (out, key) = if v.monochrome {
                (out, "gray")
            } else {
                let c = channel(3);
                (out.child(params::group_choice(ui, &group_key, &["Red", "Green", "Blue"], c, w)).child(ui.gap(2.0)), ["red", "green", "blue"][c])
            };
            let out = f.list(out, keys(key, &["Red", "Green", "Blue", "Constant"]));
            let total: i32 = mixer_row(v, key)[..3].iter().sum();
            // A total above 100 % makes the picture lighter and can clip light tones.
            let color = if total > 100 { ui.t.danger } else { ui.t.text2 };
            out.child(row().w(w).h(24.0).items_center().justify_between().child(ui.label2("Total")).child(ui.text(
                format!("{total}%"),
                crate::ui::tokens::TY,
                color,
            )))
        }
        Model::SelectiveColor(_) => {
            let names = ["Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas", "Whites", "Neutrals", "Blacks"];
            let c = channel(names.len());
            let out = f.list(out, keys("", &["method"])).child(params::group_choice(ui, &group_key, &names, c, w));
            f.list(out, keys(&names[c].to_lowercase(), &["Cyan", "Magenta", "Yellow", "Black"]))
        }
        Model::GradientMap(g) => {
            let bar = gradient::view(ui, &format!("{prefix}-gradient"), &g.gradient, g.method, w, move |st, next, phase| {
                set(
                    st,
                    phase,
                    Box::new(move |m| {
                        if let Model::GradientMap(g) = m {
                            g.gradient = next;
                        }
                    }),
                )
            });
            f.list(out.child(bar), keys("", &["smoothness", "method", "reverse", "dither"]))
        }
        Model::ColorLookup(l) => {
            let mut out = f.list(out, keys("", &["look", "file", "dither"]));
            if l.table.is_some() {
                out = out.child(ui.paragraph(format!("The table of {} is part of the document.", l.file), w));
            }
            out
        }
        Model::Invert => out.child(ui.paragraph("This adjustment inverts all colors. It has no settings.", w)),
        _ => f.list(out, fields::specs(kind).iter().map(|s| s.key.to_string())),
    }
}

fn mixer_row(v: &ChannelMixer, key: &str) -> [i32; 4] {
    match key {
        "red" => v.red,
        "green" => v.green,
        "blue" => v.blue,
        _ => v.gray,
    }
}

/// The four limits of a color range on a hue strip.
fn hue_bounds<F: Fn(&mut AppState, Edit, Change) + Clone + 'static>(f: &Fields<F>, key: &'static str, bounds: [i32; 4]) -> El {
    let (ui, w) = (f.ui, f.w);
    let field_w = ((w - 24.0) / 4.0).floor();
    let mut fields = row().w(w).justify_between();
    for (i, (name, help)) in [
        ("FalloffStart", "Start of the transition"),
        ("Start", "Start of the range"),
        ("End", "End of the range"),
        ("FalloffEnd", "End of the transition"),
    ]
    .into_iter()
    .enumerate()
    {
        let (set, id) = (f.by_key(), format!("{key}{name}"));
        let n = Num::new(bounds[i].rem_euclid(360) as f32, 0.0, 360.0, "°");
        fields = fields
            .child(ui.num_field(&format!("{}-{id}", f.prefix), "", n, field_w, move |st, v, e| set(st, &id, json!(v.round() as i64), e)).help(help));
    }
    col().w(w).gap(4.0).child(row().h(18.0).items_center().child(ui.label2("Range"))).child(fields)
}

/// The height of [`editor`] with all lists closed. A dialog uses it for its own height.
pub fn height(st: &AppState, m: &Model, histogram: bool) -> f32 {
    let row_h = size::ROW_H + GAP;
    let choice = 26.0 + GAP;
    let switch = 32.0 + GAP;
    let auto = histogram && matches!(m, Model::Levels(_) | Model::Curves(_) | Model::BrightnessContrast(_));
    let top = if auto || has_presets(st, m.key()) { size::FIELD_H + 2.0 + 2.0 * GAP } else { 0.0 };
    let body = match m {
        Model::Levels(_) => choice + 2.0 + GAP + levels::H + 12.0,
        Model::Curves(_) => choice + 2.0 + GAP + curve::H + switch,
        Model::HueSaturation(h) if h.colorize => switch + 3.0 * row_h,
        Model::HueSaturation(_) => switch + choice + 3.0 * row_h + 52.0,
        Model::ColorBalance(_) => choice + 2.0 + GAP + 3.0 * row_h + switch,
        Model::BlackAndWhite(b) => 6.0 * row_h + switch * if b.tint { 2.0 } else { 1.0 },
        Model::ChannelMixer(_) => switch + choice + 2.0 + GAP + 4.0 * row_h + 24.0,
        Model::SelectiveColor(_) => switch + choice + 4.0 * row_h,
        Model::GradientMap(_) => gradient::H + row_h + 3.0 * switch + 20.0,
        Model::Invert => 36.0,
        _ => params::height(fields::specs(m.key()), 320.0),
    };
    top + body
}

/// The name of an adjustment type.
pub fn label(kind: &str) -> &'static str {
    TYPES.iter().find(|t| t.0 == kind).map_or("Adjustment", |t| t.1)
}

/// The color of a picture after an adjustment, for previews of presets.
pub fn apply(m: &Model, rgba: &mut [u8], w: usize) {
    let p = rattlecraft_engine::studio5::adjust::prepare(m);
    for (y, line) in rgba.chunks_exact_mut((w * 4).max(4)).enumerate() {
        p.apply_row_u8(line, 0, y as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_type_has_a_window_and_a_height() {
        let st = AppState::new(true);
        for (kind, name) in TYPES {
            let m = new(kind).unwrap();
            assert!(height(&st, &m, true) > 20.0, "{kind}");
            assert_eq!(label(kind), name);
            assert_eq!(kind_of_command(&format!("image.adjustments.{kind}")).is_some(), kind != "invert");
            assert_eq!(from_command_params(&command_params(&m)), Some(m), "{kind}");
        }
        assert_eq!(kind_of_command("image.adjustments.desaturate"), None);
        assert_eq!(kind_of_command("filter.levels"), None);
    }

    #[test]
    fn a_wrong_value_changes_nothing() {
        let mut m = new("levels").unwrap();
        assert!(!set_value(&mut m, "gamma", json!(99)));
        assert_eq!(m, new("levels").unwrap());
        assert!(set_value(&mut m, "redGamma", json!(1.5)));
        assert!(matches!(&m, Model::Levels(l) if l.channels[1].gamma == 1.5));
    }

    #[test]
    fn a_drag_in_the_editor_is_one_undo_step_and_the_document_changes() {
        let mut st = AppState::new(true);
        assert!(st.run("layer.newAdjustmentLayer.levels", json!({"clip": false})));
        let before = (st.session().past.len(), of_layer(&st, st.active_layer().unwrap()));
        let write = |v: i32| -> Change {
            Box::new(move |m| {
                set_value(m, "inputBlack", json!(v));
            })
        };
        edit_layer(&mut st, Edit::Begin, write(0));
        for v in [20, 40, 60] {
            edit_layer(&mut st, Edit::Change, write(v));
        }
        edit_layer(&mut st, Edit::End, write(60));
        assert_eq!(st.session().past.len(), before.0 + 1);
        let now = of_layer(&st, st.active_layer().unwrap());
        assert!(matches!(&*now, Model::Levels(l) if l.channels[0].input_black == 60));
        st.cmd("edit.undo");
        assert_eq!(of_layer(&st, st.active_layer().unwrap()), before.1);
    }
}
