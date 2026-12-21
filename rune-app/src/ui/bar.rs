//! A horizontal bar of controls. The bar knows the position of each control, so that lists open below their field. Controls
//! that do not fit go into a menu at the end of the bar.

use rune::{Color, El, Icon, Pixels, SurfaceFit, col, el, row, text};

use super::icons;
use super::kit::{Button, Edit, Look, Ui};
use super::measure;
use super::number::Num;
use super::tokens::{TY, TY_MED, size};
use crate::app::AppState;

const GAP: f32 = 12.0;
const MORE: &str = "bar-more";

pub struct Bar<'u, 'a> {
    ui: &'u Ui<'a>,
    /// Position of the next control in the window, and the right limit.
    x: f32,
    top: f32,
    height: f32,
    end: f32,
    out: El,
    rest: Vec<El>,
}

impl<'u, 'a> Bar<'u, 'a> {
    /// A bar at the window position `at` with the size `dim`.
    pub fn new(ui: &'u Ui<'a>, at: [f32; 2], dim: [f32; 2]) -> Self {
        Self {
            ui,
            x: at[0],
            top: at[1],
            height: dim[1],
            end: at[0] + dim[0],
            out: row().w(dim[0]).h(dim[1]).gap(GAP).items_center(),
            rest: Vec::new(),
        }
    }

    /// The window position of a control of the height `h` that comes next.
    fn at(&self, h: f32) -> [f32; 2] {
        [self.x, self.top + (self.height - h) * 0.5]
    }

    /// Adds a control. `w` is its width.
    pub fn item(mut self, w: f32, e: El) -> Self {
        // The button for the rest needs its own space.
        if !self.rest.is_empty() || self.x + w > self.end - 40.0 {
            self.rest.push(e);
            return self;
        }
        self.x += w + GAP;
        let out = std::mem::replace(&mut self.out, el());
        self.out = out.child(e);
        self
    }

    pub fn sep(self) -> Self {
        let line = self.ui.vr();
        self.item(1.0, line)
    }

    pub fn title(self, ic: &'static Icon, name: &str) -> Self {
        let t = self.ui.t;
        let w = 16.0 + 8.0 + measure::med(name);
        let e = row().w(w.ceil()).gap(8.0).items_center().child(self.ui.icon(ic, 16.0, t.text2)).child(text(name.to_string()).font(TY_MED).color(t.text));
        self.item(w.ceil(), e)
    }

    pub fn note(self, s: &str) -> Self {
        let w = measure::ty(s).ceil() + 1.0;
        let e = self.ui.text(s, TY, self.ui.t.text3);
        self.item(w, e)
    }

    /// A number with its name inside the field. `widest` is the longest text of a value.
    pub fn num(self, key: &str, name: &str, n: Num, widest: &str, set: impl Fn(&mut AppState, f32, Edit) + Clone + 'static) -> Self {
        let w = Ui::num_field_w(name, widest);
        let e = self.ui.num_field(key, name, n, w, set);
        self.item(w, e)
    }

    /// A list of options with its name before the field.
    pub fn choice(self, key: &str, name: &str, options: &[&str], current: usize, pick: impl Fn(&mut AppState, usize) + Clone + 'static) -> Self {
        let field = options.iter().map(|o| measure::ty(o)).fold(24.0, f32::max).min(150.0).ceil() + 38.0;
        let label = if name.is_empty() { 0.0 } else { measure::ty(name).ceil() + 8.0 };
        let at = self.at(size::FIELD_H);
        let list: Vec<String> = options.iter().map(|o| o.to_string()).collect();
        let field_e = self.ui.select_at(key, &list, Some(current), [at[0] + label, at[1]], field, pick);
        let mut e = row().w(label + field).items_center().justify_between();
        if !name.is_empty() {
            e = e.child(text(name.to_string()).font(TY).color(self.ui.t.text3));
        }
        self.item(label + field, e.child(field_e))
    }

    pub fn toggle(self, key: &str, ic: &'static Icon, name: &str, on: bool, set: impl Fn(&mut AppState, bool) + 'static) -> Self {
        let e = self.ui.icon_btn(key, ic, name, Look::on(on)).on_press(move |st: &mut AppState| set(st, !on));
        self.item(28.0, e)
    }

    /// A few options with icons. The names are tooltips.
    pub fn icons(self, key: &str, options: &[(&'static Icon, &str)], current: usize, pick: impl Fn(&mut AppState, usize) + Clone + 'static) -> Self {
        let w = options.len() as f32 * 30.0 - 2.0;
        let e = self.ui.segmented_icons(key, options, current, pick);
        self.item(w, e)
    }

    /// A check box with its text, for options that have no clear icon.
    pub fn check(self, key: &str, name: &str, on: bool, set: impl Fn(&mut AppState, bool) + 'static) -> Self {
        let t = self.ui.t;
        let w = (14.0 + 7.0 + measure::ty(name)).ceil();
        let mark = row().size(14.0, 14.0).radius(4.0).center();
        let mark = if on { mark.fill(t.accent).child(self.ui.icon(&icons::CHECK, 11.0, t.on_accent)) } else { mark.border(1.0, t.line_strong).fill(t.control) };
        let e = row()
            .key(key.to_string())
            .role("checkbox")
            .w(w)
            .h(size::FIELD_H)
            .gap(7.0)
            .items_center()
            .hit()
            .on_press(move |st: &mut AppState| set(st, !on))
            .child(mark)
            .child(text(name.to_string()).font(TY).color(t.text2));
        self.item(w, e)
    }

    pub fn button(self, key: &str, name: &str, kind: Button, look: Look, press: impl Fn(&mut AppState) + 'static) -> Self {
        let w = Ui::btn_w(name);
        let mut e = self.ui.btn_look(key, name, kind, look);
        if look != Look::Disabled {
            e = e.on_press(press);
        }
        self.item(w, e)
    }

    pub fn icon_button(self, key: &str, ic: &'static Icon, name: &str, look: Look, press: impl Fn(&mut AppState) + 'static) -> Self {
        let mut e = self.ui.icon_btn(key, ic, name, look);
        if look != Look::Disabled {
            e = e.on_press(press);
        }
        self.item(28.0, e)
    }

    /// A color that opens the color picker.
    pub fn color(self, key: &str, name: &str, c: Color, press: impl Fn(&mut AppState) + 'static) -> Self {
        let e = self.ui.swatch(key.to_string(), c, 20.0).help(name.to_string()).hit().on_press(press);
        self.item(20.0, e)
    }

    /// A field with a picture that opens a popover, for example the brush tip.
    pub fn picture(self, key: &str, name: &str, px: &Pixels, label: &str, press: impl Fn(&mut AppState) + 'static) -> Self {
        let t = self.ui.t;
        let w = (measure::ty(label).min(120.0) + 58.0).ceil();
        let e = row()
            .key(key.to_string())
            .role("button")
            .help(name.to_string())
            .w(w)
            .h(size::FIELD_H)
            .px(6.0)
            .gap(6.0)
            .radius(size::R_FIELD)
            .items_center()
            .fill(t.control)
            .hover(t.control_hover)
            .hit()
            .on_press(press)
            .child(el().size(18.0, 18.0).radius(4.0).clip_rounded(4.0).child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill)))
            .child(text(measure::fit(label, 120.0, 12.0, 450.0)).font(TY).color(t.text))
            .child(self.ui.icon(&icons::CHEVRON_DOWN, 14.0, t.text3));
        self.item(w, e)
    }

    /// Text or buttons at the right end.
    pub fn finish(mut self) -> El {
        if self.rest.is_empty() {
            return self.out;
        }
        let open = self.ui.is_open(MORE);
        let rest = std::mem::take(&mut self.rest);
        if open {
            let h = rest.len() as f32 * 34.0 + 8.0;
            let list = rest.into_iter().fold(col().w(250.0).gap(6.0), |c, e| c.child(row().h(28.0).items_center().child(e)));
            self.ui.popover("bar-rest", [self.end - 262.0, self.top + self.height - 2.0], [262.0, h + 10.0], list, |st| st.controls.open_select = None);
        }
        let more = self.ui.icon_btn(MORE, &icons::MORE, "More options", Look::on(open)).on_press(move |st: &mut AppState| {
            st.controls.open_select = (!open).then(|| MORE.to_string());
        });
        self.out.child(more)
    }
}
