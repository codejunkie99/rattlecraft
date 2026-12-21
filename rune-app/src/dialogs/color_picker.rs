//! The color picker, and the color controls that it shares with the Color panel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::color_modes::{cmyk_to_rgb, lab_to_rgb, rgb_to_cmyk, rgb_to_lab};
use rattlecraft_engine::studio_fx::{hsv_to_rgba, rgba_to_hsv};
use rattlecraft_engine::studio5::project::history::HistoryEntry;
use rune::{Cursor, Drag, El, Phase, Pixels, SurfaceFit, col, el, row, text};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::tools::{StageInput, Tool};
use crate::ui::tokens::{TY, TY_SMALL, rgb, rgba, size};
use crate::ui::{Edit, Num, Ui, icons};

/// What gets the color.
#[derive(Clone)]
pub enum Target {
    Foreground,
    Background,
    /// The color of the active type layer.
    Type,
    /// The stroke color of the shape tools.
    ShapeStroke,
    /// Any other color. `set` gets each change: `Begin` before the first change, `End` after the last change.
    Custom {
        title: String,
        start: Rgba8,
        set: Rc<dyn Fn(&mut AppState, Rgba8, Edit)>,
    },
}

impl Target {
    fn title(&self) -> String {
        match self {
            Target::Foreground => "Foreground color".into(),
            Target::Background => "Background color".into(),
            Target::Type => "Text color".into(),
            Target::ShapeStroke => "Stroke color".into(),
            Target::Custom { title, .. } => title.clone(),
        }
    }

    fn start(&self, st: &AppState) -> Rgba8 {
        let s = st.session();
        match self {
            Target::Foreground => s.foreground,
            Target::Background => s.background,
            // Without a type layer the text tool uses the foreground color.
            Target::Type => st.active_type().map_or(s.foreground, |(_, t)| t.color),
            Target::ShapeStroke => st.tools.shape.stroke,
            Target::Custom { start, .. } => *start,
        }
    }

    fn write(&self, st: &mut AppState, c: Rgba8, phase: Edit) {
        match self {
            Target::Foreground => st.session_mut().foreground = c,
            Target::Background => st.session_mut().background = c,
            Target::Type if st.active_type().is_some() => st.edit_type("Type Color", phase, move |s| s.color = c),
            Target::Type => st.session_mut().foreground = c,
            Target::ShapeStroke => st.tools.shape.stroke = c,
            Target::Custom { set, .. } => set.clone()(st, c, phase),
        }
    }
}

/// Opens the picker. If another dialog is open, it comes back when the picker closes.
///
/// Call this function from a handler, and not from the closure of [`AppState::with_dialog`]: during that call the open
/// dialog is not in the state, so the picker cannot keep it. `set` finds the other dialog with `with_dialog` as usual.
pub fn open(st: &mut AppState, target: Target) {
    st.commit_typing();
    st.controls.open_select = None;
    // A picker does not keep another picker. The new color replaces it.
    if st.dialog_ref::<Picker>().is_some() {
        st.confirm_dialog();
    }
    let under = st.dialog.take();
    let start = target.start(st);
    let mut mix = Mix::new(start);
    let press = manage(st, &mut mix);
    st.dialog = Some(Box::new(Picker { title: target.title(), target, start, mix, press, under, step: Step::Waiting }));
    st.touch();
}

/// The same for a color of a panel or a dialog.
pub fn pick(st: &mut AppState, title: &str, start: Rgba8, set: impl Fn(&mut AppState, Rgba8, Edit) + 'static) {
    open(st, Target::Custom { title: title.to_string(), start, set: Rc::new(set) });
}

// ---- Color model ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Model {
    #[default]
    Rgb,
    Hsb,
    Lab,
    Cmyk,
}

/// The description of one number of a color model.
pub struct Channel {
    /// Short name for fields, and name for sliders.
    pub short: &'static str,
    pub name: &'static str,
    min: f32,
    max: f32,
    unit: &'static str,
}

const fn channel(short: &'static str, name: &'static str, min: f32, max: f32, unit: &'static str) -> Channel {
    Channel { short, name, min, max, unit }
}

impl Model {
    pub const ALL: [Model; 4] = [Model::Rgb, Model::Hsb, Model::Lab, Model::Cmyk];

    pub fn name(self) -> &'static str {
        ["RGB", "HSB", "Lab", "CMYK"][self as usize]
    }

    pub fn channels(self) -> &'static [Channel] {
        match self {
            Model::Rgb => RGB,
            Model::Hsb => HSB,
            Model::Lab => LAB,
            Model::Cmyk => CMYK,
        }
    }
}

const RGB: &[Channel] = &[channel("R", "Red", 0.0, 255.0, ""), channel("G", "Green", 0.0, 255.0, ""), channel("B", "Blue", 0.0, 255.0, "")];
const HSB: &[Channel] =
    &[channel("H", "Hue", 0.0, 360.0, "°"), channel("S", "Saturation", 0.0, 100.0, "%"), channel("B", "Brightness", 0.0, 100.0, "%")];
const LAB: &[Channel] =
    &[channel("L", "Lightness", 0.0, 100.0, ""), channel("a", "Green to red", -128.0, 127.0, ""), channel("b", "Blue to yellow", -128.0, 127.0, "")];
const CMYK: &[Channel] = &[
    channel("C", "Cyan", 0.0, 100.0, "%"),
    channel("M", "Magenta", 0.0, 100.0, "%"),
    channel("Y", "Yellow", 0.0, 100.0, "%"),
    channel("K", "Black", 0.0, 100.0, "%"),
];

/// One color in all models. The model that changed last keeps its exact numbers, also when they are outside of RGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    rgb: Rgba8,
    /// Hue 0 to 360, saturation and brightness 0 to 100.
    hsb: [f32; 3],
    lab: [f32; 3],
    /// Percent.
    cmyk: [f32; 4],
    /// The model of the last change.
    from: Model,
}

impl Default for Mix {
    fn default() -> Self {
        Self::new(Rgba8::black())
    }
}

impl Mix {
    pub fn new(c: Rgba8) -> Self {
        let mut m = Self { rgb: c, hsb: [0.0; 3], lab: [0.0; 3], cmyk: [0.0; 4], from: Model::Rgb };
        m.set_rgb(c);
        m
    }

    pub fn rgb(&self) -> Rgba8 {
        self.rgb
    }

    pub fn hsb(&self) -> [f32; 3] {
        self.hsb
    }

    pub fn get(&self, model: Model, i: usize) -> f32 {
        match model {
            Model::Rgb => [self.rgb.r, self.rgb.g, self.rgb.b][i.min(2)] as f32,
            Model::Hsb => self.hsb[i.min(2)],
            Model::Lab => self.lab[i.min(2)],
            Model::Cmyk => self.cmyk[i.min(3)],
        }
    }

    pub fn set(&mut self, model: Model, i: usize, v: f32) {
        match model {
            Model::Rgb => {
                let mut c = [self.rgb.r, self.rgb.g, self.rgb.b];
                c[i.min(2)] = v.round().clamp(0.0, 255.0) as u8;
                self.set_rgb(Rgba8::new(c[0], c[1], c[2], self.rgb.a));
            }
            Model::Hsb => {
                let mut c = self.hsb;
                c[i.min(2)] = v;
                self.set_hsb(c);
            }
            Model::Lab => {
                self.lab[i.min(2)] = v;
                let c = lab_to_rgb(self.lab[0], self.lab[1], self.lab[2], self.rgb.a);
                self.take(c, Model::Lab);
            }
            Model::Cmyk => {
                self.cmyk[i.min(3)] = v;
                let k = self.cmyk.map(|v| v / 100.0);
                self.take(cmyk_to_rgb(k[0], k[1], k[2], k[3], self.rgb.a), Model::Cmyk);
            }
        }
    }

    pub fn set_rgb(&mut self, c: Rgba8) {
        self.take(c, Model::Rgb);
    }

    pub fn set_hsb(&mut self, hsb: [f32; 3]) {
        self.hsb = [hsb[0].clamp(0.0, 360.0), hsb[1].clamp(0.0, 100.0), hsb[2].clamp(0.0, 100.0)];
        let c = hsv_to_rgba(self.hsb[0], self.hsb[1] / 100.0, self.hsb[2] / 100.0);
        self.take(Rgba8::new(c.r, c.g, c.b, self.rgb.a), Model::Hsb);
    }

    /// Uses an RGB color that comes from the numbers of the model `from`. Those numbers stay.
    fn take(&mut self, c: Rgba8, from: Model) {
        self.rgb = c;
        self.from = from;
        if from != Model::Hsb {
            let (h, s, v) = rgba_to_hsv(c);
            // A gray color has no hue and black has no saturation. The old values stay, so that the handles do not jump.
            if s > 0.0 && v > 0.0 {
                self.hsb[0] = h;
            }
            if v > 0.0 {
                self.hsb[1] = s * 100.0;
            }
            self.hsb[2] = v * 100.0;
        }
        if from != Model::Lab {
            self.lab = rgb_to_lab(c);
        }
        if from != Model::Cmyk {
            self.cmyk = rgb_to_cmyk(c).map(|v| v * 100.0);
        }
    }

    pub fn hex(&self) -> String {
        hex(self.rgb)
    }

    /// The bits of all numbers, for the key of a cached picture.
    fn bits(&self) -> Vec<u32> {
        let c = self.rgb;
        let mut v = vec![u32::from_be_bytes([c.r, c.g, c.b, c.a])];
        v.extend(self.hsb.iter().chain(&self.lab).chain(&self.cmyk).map(|v| v.to_bits()));
        v
    }
}

pub fn hex(c: Rgba8) -> String {
    format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// Reads `#rrggbb`, `rrggbb`, `rgb` or three numbers from 0 to 255.
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    let numbers: Vec<&str> = t.split([',', ' ', ';']).filter(|p| !p.is_empty()).collect();
    if numbers.len() == 3 {
        let mut c = [0u8; 3];
        for (o, n) in c.iter_mut().zip(numbers) {
            *o = n.parse().ok()?;
        }
        return Some(c);
    }
    if !t.is_ascii() || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let long = match t.len() {
        3 => t.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => t.to_string(),
        _ => return None,
    };
    let v = u32::from_str_radix(&long, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// CIE76 difference of two colors.
pub fn difference(a: Rgba8, b: Rgba8) -> f32 {
    let (a, b) = (rgb_to_lab(a), rgb_to_lab(b));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// What the press of the document can print.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    /// The nearest color that ink can show.
    pub near: Rgba8,
    pub out: bool,
}

const CONVERT: &str = "image.convertColors";
/// Smaller differences come from the tables of the profile, and nobody sees them.
const VISIBLE: f32 = 5.0;

fn convert(st: &mut AppState, from: &str, to: &str, c: &[f32]) -> Option<Vec<f32>> {
    let s = st.session_mut();
    // This is a question, not a step of an action.
    let recording = std::mem::replace(&mut s.recording, false);
    let r = s.dispatch(CONVERT, &json!({"from": from, "to": to, "colors": [c]}));
    s.recording = recording;
    let r = r.ok()?;
    r["colors"][0].as_array()?.iter().map(|v| v.as_f64().map(|v| v as f32)).collect()
}

/// Calculates the ink values with the profiles of the document. Without color management in the engine the simple
/// formula stays, and the result is `None`.
pub fn manage(st: &mut AppState, m: &mut Mix) -> Option<Press> {
    if !commands::exists(CONVERT) {
        return None;
    }
    let color = |v: Vec<f32>, a: u8| {
        <[f32; 3]>::try_from(v).ok().map(|v| v.map(|v| v.round().clamp(0.0, 255.0) as u8)).map(|c| Rgba8::new(c[0], c[1], c[2], a))
    };
    if m.from == Model::Cmyk {
        let c = color(convert(st, "Press", "Document", &m.cmyk)?, m.rgb.a)?;
        m.take(c, Model::Cmyk);
        return Some(Press { near: c, out: false });
    }
    let c = m.rgb;
    let ink = <[f32; 4]>::try_from(convert(st, "Document", "Press", &[c.r as f32, c.g as f32, c.b as f32])?).ok()?;
    m.cmyk = ink.map(|v| v.clamp(0.0, 100.0));
    let near = color(convert(st, "Press", "Document", &ink)?, c.a)?;
    Some(Press { near, out: difference(c, near) > VISIBLE })
}

// ---- Pictures ----

/// Small pictures of controls. A picture is calculated again only when its input changes.
#[derive(Default)]
pub struct Pictures(RefCell<HashMap<String, (u64, Pixels)>>);

impl Pictures {
    pub fn get(&self, key: &str, input: impl Hash, make: impl FnOnce() -> ([u32; 2], Vec<u8>)) -> Pixels {
        let mut h = DefaultHasher::new();
        input.hash(&mut h);
        let id = h.finish();
        if let Some((old, px)) = self.0.borrow().get(key)
            && *old == id
        {
            return px.clone();
        }
        let (size, data) = make();
        let px = Pixels::from_rgba(size[0], size[1], data);
        self.0.borrow_mut().insert(key.to_string(), (id, px.clone()));
        px
    }
}

/// One row of colors.
pub fn strip(n: u32, color: impl Fn(f32) -> Rgba8) -> ([u32; 2], Vec<u8>) {
    let n = n.max(2);
    let data = (0..n).flat_map(|i| {
        let c = color(i as f32 / (n - 1) as f32);
        [c.r, c.g, c.b, 255]
    });
    ([n, 1], data.collect())
}

fn square_picture(hue: f32, w: u32, h: u32) -> ([u32; 2], Vec<u8>) {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let c = hsv_to_rgba(hue, x as f32 / (w - 1) as f32, 1.0 - y as f32 / (h - 1) as f32);
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    ([w, h], out)
}

// ---- Controls ----

/// Gets the changes of a color control.
pub type Set = fn(&mut AppState, Mix, Edit);

pub fn fill(c: Rgba8) -> rune::Color {
    rgb(c.r, c.g, c.b)
}

/// The round handle of the square and of the hue strip. Its center is at `at`.
fn handle(at: [f32; 2], c: Rgba8) -> El {
    el().absolute(at[0].round() - 8.0, at[1].round() - 8.0)
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(rgba(0, 0, 0, 0.55))
        .inert()
        .child(el().absolute(1.0, 1.0).size(14.0, 14.0).radius(7.0).fill(rgb(255, 255, 255)))
        .child(el().absolute(3.0, 3.0).size(10.0, 10.0).radius(5.0).fill(fill(c)))
}

/// A picture that changes a color with a drag. `at` gets the position in the picture, 0 to 1 on both axes.
fn drag_area(key: &str, dim: [f32; 2], px: &Pixels, mix: Mix, at: fn(Mix, [f32; 2]) -> Mix, set: Set) -> El {
    el().key(key.to_string())
        .role("slider")
        .size(dim[0], dim[1])
        .cursor(Cursor::Crosshair)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let p = [(d.x / dim[0]).clamp(0.0, 1.0), (d.y / dim[1]).clamp(0.0, 1.0)];
            match d.phase {
                Phase::Down => {
                    st.commit_typing();
                    st.panels.color.before = Some(mix);
                    set(st, mix, Edit::Begin);
                    set(st, at(mix, p), Edit::Change);
                }
                Phase::Move => set(st, at(mix, p), Edit::Change),
                Phase::Up => {
                    let before = st.panels.color.before.take().unwrap_or(mix);
                    set(st, if d.cancelled() { before } else { at(mix, p) }, Edit::End);
                }
            }
        })
        .child(el().size(dim[0], dim[1]).radius(4.0).clip_rounded(4.0).inert().child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill)))
}

/// Saturation to the right and brightness to the top.
pub fn square(ui: &Ui, key: &str, mix: Mix, dim: [f32; 2], set: Set) -> El {
    let [h, s, b] = mix.hsb();
    let px = ui.s.panels.color.pictures.get(key, h.to_bits(), || square_picture(h, dim[0] as u32, dim[1] as u32));
    let at = [dim[0] * s / 100.0, dim[1] * (1.0 - b / 100.0)];
    drag_area(
        key,
        dim,
        &px,
        mix,
        |mut m, p| {
            m.set_hsb([m.hsb()[0], p[0] * 100.0, (1.0 - p[1]) * 100.0]);
            m
        },
        set,
    )
    .help("Saturation and brightness")
    .child(handle(at, mix.rgb()))
}

/// The hue strip. A strip that is higher than wide has 0° at the bottom.
pub fn hue_strip(ui: &Ui, key: &str, mix: Mix, dim: [f32; 2], set: Set) -> El {
    let upright = dim[1] > dim[0];
    let px = ui.s.panels.color.pictures.get(key, upright, || {
        let (size, data) = strip(256, |p| hsv_to_rgba(if upright { 1.0 - p } else { p } * 360.0, 1.0, 1.0));
        (if upright { [size[1], size[0]] } else { size }, data)
    });
    let k = mix.hsb()[0] / 360.0;
    let (at, change): ([f32; 2], fn(Mix, [f32; 2]) -> Mix) = if upright {
        ([dim[0] * 0.5, dim[1] * (1.0 - k)], |m, p| with_hue(m, 1.0 - p[1]))
    } else {
        ([dim[0] * k, dim[1] * 0.5], |m, p| with_hue(m, p[0]))
    };
    drag_area(key, dim, &px, mix, change, set).help("Hue").child(handle(at, hsv_to_rgba(mix.hsb()[0], 1.0, 1.0)))
}

fn with_hue(mut m: Mix, k: f32) -> Mix {
    let [_, s, b] = m.hsb();
    m.set_hsb([(k * 360.0).round(), s, b]);
    m
}

fn number(mix: Mix, model: Model, i: usize) -> Num {
    let c = &model.channels()[i];
    let mut n = Num::new(mix.get(model, i).round(), c.min, c.max, c.unit);
    // A plus sign has no meaning for a coordinate.
    n.signed = false;
    n
}

/// A small field for one number of a color model.
pub fn field(ui: &Ui, key: &str, mix: Mix, model: Model, i: usize, w: f32, set: Set) -> El {
    let n = number(mix, model, i);
    ui.num_field(key, model.channels()[i].short, n, w, move |st, v, phase| set(st, changed(mix, model, i, n.value, v), phase))
}

/// A slider for one number of a color model. The track shows the colors that the slider can reach.
pub fn slider(ui: &Ui, key: &str, mix: Mix, model: Model, i: usize, w: f32, set: Set) -> El {
    let c = &model.channels()[i];
    let n = number(mix, model, i);
    let track = ui.s.panels.color.pictures.get(key, (model, mix.bits()), || {
        strip(64, |p| {
            if (model, i) == (Model::Hsb, 0) {
                return hsv_to_rgba(p * 360.0, 1.0, 1.0);
            }
            let mut m = mix;
            m.set(model, i, c.min + (c.max - c.min) * p);
            m.rgb()
        })
    });
    let default = if model == Model::Lab && i > 0 { 0.0 } else { n.value };
    ui.slider_on(key, c.name, n, default, w, &track, move |st, v, phase| set(st, changed(mix, model, i, n.value, v), phase))
}

/// The field shows a rounded number. Without a change of that number the exact color stays.
fn changed(mut mix: Mix, model: Model, i: usize, shown: f32, v: f32) -> Mix {
    if v != shown {
        mix.set(model, i, v);
    }
    mix
}

/// The hexadecimal value. Press it to type or to paste a color.
pub fn hex_field(ui: &Ui, key: &str, mix: Mix, w: f32, set: Set) -> El {
    if ui.is_typing(key) {
        return ui.input("typing-input", &ui.s.controls.typing_edit.0, "", w, |st: &mut AppState| &mut st.controls.typing_edit.0);
    }
    let t = ui.t;
    let id = key.to_string();
    row()
        .key(key.to_string())
        .role("textbox")
        .help("Color as a hexadecimal number")
        .w(w)
        .h(size::FIELD_H)
        .px(8.0)
        .gap(8.0)
        .radius(size::R_FIELD)
        .items_center()
        .justify_between()
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .on_press(move |st: &mut AppState| {
            st.begin_typing(&id, &mix.hex(), move |st, typed| match parse_hex(typed) {
                Some(c) if c != [mix.rgb().r, mix.rgb().g, mix.rgb().b] => set_once(st, mix, c, set),
                Some(_) => {}
                None => st.error("This is not a color. Type 6 hexadecimal digits, for example 3a7bd5."),
            });
        })
        .child(text("Hex").font(TY).color(t.text3))
        .child(text(mix.hex()).font(TY).color(t.text))
}

/// One change with a complete gesture.
pub fn set_once(st: &mut AppState, mut mix: Mix, c: [u8; 3], set: Set) {
    set(st, mix, Edit::Begin);
    mix.set_rgb(Rgba8::new(c[0], c[1], c[2], mix.rgb().a));
    set(st, mix, Edit::Change);
    set(st, mix, Edit::End);
}

/// The number of squares of the side `side` in a line of the width `w`, with 4 pixels between them.
pub fn per_line(w: f32, side: f32) -> usize {
    (((w + 4.0) / (side + 4.0)) as usize).max(1)
}

/// Color squares in lines. `press` gets the position in the list.
pub fn swatches<'c>(
    ui: &Ui,
    key: &str,
    colors: impl IntoIterator<Item = (&'c str, Rgba8)>,
    w: f32,
    side: f32,
    press: impl Fn(&mut AppState, usize) + Clone + 'static,
) -> El {
    let n = per_line(w, side);
    let mut out = col().w(w).gap(4.0);
    let mut line = row().gap(4.0);
    let mut used = 0;
    for (i, (name, c)) in colors.into_iter().enumerate() {
        if used == n {
            out = out.child(std::mem::replace(&mut line, row().gap(4.0)));
            used = 0;
        }
        let press = press.clone();
        line = line.child(
            ui.swatch(format!("{key}-{i}"), fill(c), side)
                .role("button")
                .help(name.to_string())
                .hit()
                .on_press(move |st: &mut AppState| press(st, i)),
        );
        used += 1;
    }
    if used > 0 { out.child(line) } else { out }
}

/// The warning about a color that ink cannot show. A press uses the nearest color that it can show.
pub fn gamut_button(ui: &Ui, key: &str, mix: Mix, press: Press, set: Set) -> El {
    let near = press.near;
    row()
        .key(key.to_string())
        .role("button")
        .help("The press cannot print this color. Press to use the nearest color")
        .h(size::FIELD_H)
        .px(6.0)
        .gap(6.0)
        .radius(size::R_FIELD)
        .items_center()
        .hover(ui.t.hover)
        .hit()
        .on_press(move |st: &mut AppState| set_once(st, mix, [near.r, near.g, near.b], set))
        .child(ui.icon(&icons::WARNING, 14.0, ui.t.text2))
        .child(ui.swatch(format!("{key}-near"), fill(near), 14.0))
        .child(text("Not printable").font(TY_SMALL).color(ui.t.text2))
}

// ---- The window ----

/// The undo step of the picker. All changes of one picker are one step.
enum Step {
    Waiting,
    /// `set` got `Begin`. The document did not change.
    Open,
    /// The first change made an undo step: its number and its name, and what the history had before.
    Pushed {
        at: usize,
        label: String,
        future: Vec<HistoryEntry>,
        labels: Vec<String>,
        dirty: bool,
    },
}

pub struct Picker {
    target: Target,
    title: String,
    start: Rgba8,
    mix: Mix,
    press: Option<Press>,
    /// The dialog that was open before.
    under: Option<Box<dyn Dialog>>,
    step: Step,
}

const DIM: [f32; 2] = [420.0, 372.0];
const SIDE: f32 = 224.0;
const STRIP: f32 = 16.0;
const RIGHT: f32 = 152.0;

/// The receiver of all controls of the window.
fn change(st: &mut AppState, mix: Mix, phase: Edit) {
    st.with_dialog::<Picker>(|d, st| d.change(st, mix, phase));
}

impl Picker {
    fn change(&mut self, st: &mut AppState, mix: Mix, phase: Edit) {
        // The target gets `Begin` one time, before the first change.
        if phase == Edit::Begin {
            return;
        }
        let old = self.mix.rgb();
        self.mix = mix;
        self.press = manage(st, &mut self.mix);
        if self.mix.rgb() != old {
            self.send(st, self.mix.rgb(), Edit::Change);
        }
    }

    /// Gives a color to the target. The other dialog is in the state during the call, because the target can be a part of it.
    fn send(&mut self, st: &mut AppState, c: Rgba8, phase: Edit) {
        st.dialog = self.under.take();
        if matches!(self.step, Step::Waiting) {
            self.step = Step::Open;
            let s = st.session_mut();
            let (past, labels, dirty) = (s.past.len(), s.history_labels.clone(), s.dirty);
            // A new undo step removes the steps for Redo. Cancel brings them back.
            let future = std::mem::take(&mut s.future);
            self.target.write(st, self.start, Edit::Begin);
            self.target.write(st, c, phase);
            let alone = st.dialog.is_none();
            let s = st.session_mut();
            if alone && s.past.len() == past + 1 && s.future.is_empty() {
                let label = s.past[past].label.clone();
                self.step = Step::Pushed { at: past + 1, label, future, labels, dirty };
            } else if s.past.len() == past {
                s.future = future;
            }
        } else {
            self.target.write(st, c, phase);
        }
        self.under = st.dialog.take();
    }

    /// Removes the undo step of the picker, if it is still the last one.
    fn forget_step(&mut self, st: &mut AppState) {
        let Step::Pushed { at, label, future, labels, dirty } = std::mem::replace(&mut self.step, Step::Waiting) else { return };
        let s = st.session_mut();
        if s.past.len() != at || s.past.last().is_none_or(|p| p.label != label) {
            return;
        }
        if s.undo() {
            (s.future, s.history_labels, s.dirty) = (future, labels, dirty);
        }
        st.touch();
    }
}

impl Dialog for Picker {
    fn title(&self, _st: &AppState) -> String {
        self.title.clone()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Inspector { w: DIM[0], h: DIM[1] }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let m = self.mix;
        let start = self.start;
        let half = |key: &str, c: Rgba8, name: &str| {
            col()
                .gap(4.0)
                .w(RIGHT * 0.5)
                .child(el().key(key.to_string()).size(RIGHT * 0.5, 40.0).fill(fill(c)).help(name.to_string()))
                .child(ui.hint(name))
        };
        let compare = el()
            .size(RIGHT, 58.0)
            .child(
                el().absolute(0.0, 0.0)
                    .size(RIGHT, 40.0)
                    .radius(size::R_BUTTON)
                    .clip_rounded(size::R_BUTTON)
                    .child(el().size(RIGHT, 40.0).fill(t.control)),
            )
            .child(el().absolute(0.0, 0.0).child(half("cp-new", m.rgb(), "New")))
            .child(
                el().absolute(RIGHT * 0.5, 0.0)
                    .key("cp-back")
                    .role("button")
                    .hit()
                    .on_press(move |st: &mut AppState| set_once(st, m, [start.r, start.g, start.b], change))
                    .child(half("cp-old", start, "Current")),
            );
        let fw = (RIGHT - 8.0) * 0.5;
        let column = |model: Model| {
            let mut c = col().gap(4.0);
            for i in 0..model.channels().len() {
                c = c.child(field(ui, &format!("cp-{}-{i}", model.name().to_lowercase()), m, model, i, fw, change));
            }
            c
        };
        let numbers = col()
            .gap(12.0)
            .child(row().gap(8.0).child(column(Model::Hsb)).child(column(Model::Rgb)))
            .child(row().gap(8.0).child(column(Model::Lab)).child(column(Model::Cmyk)));
        let mut below = row().w(SIDE + 12.0 + STRIP).h(size::FIELD_H).gap(8.0).items_center().child(hex_field(ui, "cp-hex", m, 112.0, change));
        if let Some(p) = self.press.filter(|p| p.out) {
            below = below.child(gamut_button(ui, "cp-gamut", m, p, change));
        }
        let left = col()
            .gap(12.0)
            .child(row().gap(12.0).child(square(ui, "cp-square", m, [SIDE, SIDE], change)).child(hue_strip(ui, "cp-hue", m, [STRIP, SIDE], change)))
            .child(below);
        let top = row().gap(16.0).child(left).child(col().gap(8.0).child(compare).child(numbers));

        let list = &ui.s.session().swatches;
        let colors: Vec<(&str, Rgba8)> = list.iter().take(2 * per_line(DIM[0], 18.0)).map(|(n, c)| (n.as_str(), *c)).collect();
        let grid = swatches(ui, "cp-swatch", colors, DIM[0], 18.0, move |st, i| {
            if let Some(c) = st.session().swatches.get(i).map(|s| s.1) {
                set_once(st, m, [c.r, c.g, c.b], change);
            }
        });
        let hint = row()
            .h(16.0)
            .gap(6.0)
            .items_center()
            .child(ui.icon(&icons::EYEDROPPER, 12.0, t.text3))
            .child(ui.hint("Press the picture to take a color from it."));
        col().w(DIM[0]).h(DIM[1]).justify_between().child(top).child(grid).child(hint)
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if !matches!(self.step, Step::Waiting) {
            self.send(st, self.mix.rgb(), Edit::End);
        }
        if matches!(self.target, Target::Foreground | Target::Background) {
            crate::panels::color::remember(st, self.mix.rgb());
        }
        st.dialog = self.under.take();
        true
    }

    fn cancel(&mut self, st: &mut AppState) {
        if !matches!(self.step, Step::Waiting) {
            self.send(st, self.start, Edit::Change);
            self.send(st, self.start, Edit::End);
            self.forget_step(st);
        }
        st.dialog = self.under.take();
    }

    /// Takes the color of the picture under the pointer.
    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.cancelled {
            if let Some(m) = st.panels.color.before.take() {
                self.change(st, m, Edit::End);
            }
            return true;
        }
        if e.down() {
            st.panels.color.before = Some(self.mix);
        }
        if let Some(c) = st.pick_color(e.pixel()) {
            let mut m = self.mix;
            m.set_rgb(Rgba8::new(c.r, c.g, c.b, m.rgb().a));
            self.change(st, m, if e.up() { Edit::End } else { Edit::Change });
        }
        if e.up() {
            st.panels.color.before = None;
        }
        true
    }
}

/// States for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("color_picker", |st| {
        st.session_mut().foreground = Rgba8::new(214, 92, 48, 255);
        open(st, Target::Foreground);
        let mut m = Mix::new(Rgba8::new(214, 92, 48, 255));
        m.set_hsb([202.0, 68.0, 86.0]);
        change(st, m, Edit::Change);
    })]
}

/// The JSON form of a color for commands.
pub fn to_json(c: Rgba8) -> Value {
    json!([c.r, c.g, c.b])
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORANGE: Rgba8 = Rgba8 { r: 250, g: 140, b: 10, a: 255 };

    fn drag(st: &mut AppState, c: Rgba8) {
        let m = st.dialog_ref::<Picker>().unwrap().mix;
        set_once(st, m, [c.r, c.g, c.b], change);
    }

    #[test]
    fn the_models_agree_and_gray_keeps_the_hue() {
        let mut m = Mix::new(Rgba8::new(255, 0, 0, 255));
        assert_eq!(m.hsb(), [0.0, 100.0, 100.0]);
        assert!((m.get(Model::Lab, 0) - 53.2).abs() < 0.5, "{}", m.get(Model::Lab, 0));
        assert_eq!(m.get(Model::Cmyk, 1).round(), 100.0);
        m.set_hsb([210.0, 50.0, 80.0]);
        assert_eq!(m.rgb(), Rgba8::new(102, 153, 204, 255));
        m.set(Model::Hsb, 1, 0.0);
        assert_eq!((m.rgb(), m.hsb()[0]), (Rgba8::new(204, 204, 204, 255), 210.0));
        m.set(Model::Hsb, 2, 0.0);
        m.set_rgb(Rgba8::black());
        assert_eq!(m.hsb(), [210.0, 0.0, 0.0]);
        // Numbers outside of RGB stay in their fields.
        m.set(Model::Lab, 0, 60.0);
        m.set(Model::Lab, 1, 120.0);
        assert_eq!((m.get(Model::Lab, 0), m.get(Model::Lab, 1)), (60.0, 120.0));
        // The transparency is not a part of the picker.
        let mut m = Mix::new(Rgba8::new(1, 2, 3, 77));
        for (model, i, v) in [(Model::Rgb, 0, 9.0), (Model::Hsb, 2, 50.0), (Model::Lab, 0, 40.0), (Model::Cmyk, 3, 10.0)] {
            m.set(model, i, v);
            assert_eq!(m.rgb().a, 77, "{model:?}");
        }
    }

    #[test]
    fn hexadecimal_text_has_several_forms() {
        assert_eq!(parse_hex(" #3a7BD5 "), Some([0x3a, 0x7b, 0xd5]));
        assert_eq!(parse_hex("f80"), Some([255, 136, 0]));
        assert_eq!(parse_hex("12, 200, 255"), Some([12, 200, 255]));
        for bad in ["", "#", "12345", "ggg", "1,2", "300, 1, 1", "ééé", "#12 34"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
        assert_eq!(hex(Rgba8::new(1, 171, 255, 255)), "01abff");
    }

    #[test]
    fn cancel_gives_the_old_color_and_confirm_the_new_one() {
        let mut st = AppState::new(true);
        let old = st.session().foreground;
        open(&mut st, Target::Foreground);
        drag(&mut st, ORANGE);
        assert_eq!(st.session().foreground, ORANGE);
        st.cancel_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().foreground, old);
        open(&mut st, Target::Background);
        drag(&mut st, ORANGE);
        assert!(st.confirm_dialog());
        assert!(st.dialog.is_none());
        assert_eq!((st.session().background, st.session().foreground), (ORANGE, old));
        assert_eq!(st.panels.color.recent.first(), Some(&ORANGE));
    }

    fn fill_layer(st: &mut AppState, c: Rgba8, phase: Edit) {
        let changed = st.active_layer().is_some_and(|l| l.pixels.get_pixel(0, 0) != c);
        st.edit_layer("Fill", phase, changed, |l| l.pixels.fill_all(c));
    }

    #[test]
    fn a_color_of_the_document_is_one_undo_step() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        let before = st.active_layer().unwrap().pixels.data.clone();
        // One step for Redo, which Cancel must keep.
        st.edit_once("Name", |s| s.rename_active_layer("Other"));
        st.session_mut().undo();
        st.session_mut().dirty = false;
        let (steps, labels) = (st.session().past.len(), st.session().history_labels.clone());
        let start = st.active_layer().unwrap().pixels.get_pixel(0, 0);

        pick(&mut st, "Fill", start, fill_layer);
        drag(&mut st, ORANGE);
        drag(&mut st, Rgba8::white());
        assert_eq!(st.session().past.len(), steps + 1);
        st.cancel_dialog();
        assert_eq!(st.active_layer().unwrap().pixels.data, before);
        assert_eq!((st.session().past.len(), &st.session().history_labels), (steps, &labels));
        assert!(st.session().can_redo() && !st.session().dirty && !st.gesture_active());

        pick(&mut st, "Fill", start, fill_layer);
        drag(&mut st, ORANGE);
        drag(&mut st, Rgba8::white());
        st.confirm_dialog();
        assert_eq!(st.active_layer().unwrap().pixels.get_pixel(0, 0), Rgba8::white());
        assert_eq!(st.session().past.len(), steps + 1);
        assert!(!st.gesture_active());
        st.cmd("edit.undo");
        assert_eq!(st.active_layer().unwrap().pixels.data, before);
    }

    #[test]
    fn a_picker_without_a_change_does_nothing() {
        let mut st = AppState::new(true);
        let steps = st.session().past.len();
        pick(&mut st, "Fill", ORANGE, |_, _, _| panic!("no change"));
        st.confirm_dialog();
        pick(&mut st, "Fill", ORANGE, |_, _, _| panic!("no change"));
        st.cancel_dialog();
        assert_eq!(st.session().past.len(), steps);
    }

    struct Other {
        color: Rgba8,
        cancelled: bool,
    }

    impl Dialog for Other {
        fn title(&self, _st: &AppState) -> String {
            "Other".into()
        }
        fn place(&self, _st: &AppState) -> Place {
            Place::Inspector { w: 100.0, h: 100.0 }
        }
        fn view(&self, _ui: &Ui) -> El {
            el()
        }
        fn confirm(&mut self, _st: &mut AppState) -> bool {
            true
        }
        fn cancel(&mut self, _st: &mut AppState) {
            self.cancelled = true;
        }
    }

    #[test]
    fn the_other_dialog_gets_the_color_and_comes_back() {
        let mut st = AppState::new(true);
        let set = |st: &mut AppState, c: Rgba8, _: Edit| st.with_dialog::<Other>(|d, _| d.color = c);
        for confirm in [true, false] {
            st.open_dialog(Other { color: Rgba8::black(), cancelled: false });
            st.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
            pick(&mut st, "Shadow", Rgba8::black(), set);
            assert!(st.dialog_ref::<Other>().is_none());
            drag(&mut st, ORANGE);
            if confirm {
                st.confirm_dialog();
            } else {
                st.cancel_dialog();
            }
            let d = st.dialog_ref::<Other>().expect("the first dialog is open again");
            assert_eq!((d.color, d.cancelled), (if confirm { ORANGE } else { Rgba8::black() }, false));
            assert!(st.preview_active(), "the first dialog keeps its preview");
            st.cancel_dialog();
            assert!(!st.preview_active());
        }
    }

    #[test]
    fn type_and_stroke_colors_reach_the_engine() {
        let mut st = AppState::new(true);
        open(&mut st, Target::ShapeStroke);
        drag(&mut st, ORANGE);
        st.confirm_dialog();
        assert_eq!(st.tools.shape.stroke, ORANGE);
        let id = st.session_mut().add_type_layer("Text".into(), 10, 10, 30.0);
        let steps = st.session().past.len();
        open(&mut st, Target::Type);
        drag(&mut st, ORANGE);
        drag(&mut st, Rgba8::white());
        st.confirm_dialog();
        assert_eq!(st.session().type_specs[&id].color, Rgba8::white());
        assert_eq!(st.session().past.len(), steps + 1);
    }
}
