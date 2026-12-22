//! Parts that the workspaces share: the pixels of the active layer, the speed of the live preview, and a few controls.

use std::sync::Arc;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::doc::{Layer, LayerKind};
use rattlecraft_engine::raster::{Mask8, Surface};
use rayon::prelude::*;
use rune::{Color, El, Icon, Shape, col, el, icon, row, text};

use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::tools::handles;
use crate::ui::tokens::{TY, TY_MED, size};
use crate::ui::{Edit, Look, Ui, icons, measure};

/// The width of a workspace.
pub const W: f32 = 328.0;
/// The width of its content: without the line at the left side and the space of the scroll area.
pub const INNER: f32 = W - 1.0 - 32.0;

/// The active layer at the time when the workspace opened.
pub struct Source {
    pub id: u32,
    pub px: Arc<Surface>,
    /// Position of the first pixel in the document.
    pub at: [i32; 2],
}

/// The reason why a filter cannot change this layer.
fn problem(l: &Layer) -> Option<&'static str> {
    if !l.has_pixels || l.pixels.data.is_empty() {
        Some("This layer has no pixels. Select a pixel layer, or rasterize this layer first.")
    } else if l.flags.locked_all || l.flags.locked_pixels {
        Some("This layer is locked. Unlock it in the Layers panel first.")
    } else {
        None
    }
}

impl Source {
    /// The active layer, or a message that says what the person can do.
    pub fn of(st: &AppState) -> Result<Self, String> {
        let l = st.active_layer().ok_or("The document has no layer. Add a layer first.")?;
        match problem(l) {
            Some(text) => Err(text.into()),
            None => Ok(Self { id: l.id, px: Arc::new(l.pixels.clone_surface()), at: [l.offset_x, l.offset_y] }),
        }
    }

    pub fn long_side(&self) -> u32 {
        self.px.w.max(self.px.h)
    }

    /// Document position to a position in the layer.
    pub fn local(&self, doc: [f32; 2]) -> [f32; 2] {
        [doc[0] - self.at[0] as f32, doc[1] - self.at[1] as f32]
    }

    /// Shows other pixels for this layer on the canvas. A selection limits the change, in the same way as in the engine.
    /// `AppState::preview_cancel` brings the document back.
    pub fn show(&self, st: &mut AppState, px: Surface) {
        if !st.preview_active() {
            st.preview_reset();
        }
        let s = st.session_mut();
        let px = if s.doc.has_selection { limited(&self.px, px, self.at, &s.doc.selection) } else { px };
        if let Some(l) = s.doc.layers.iter_mut().find(|l| l.id == self.id) {
            l.pixels = px;
        }
        st.touch();
    }
}

/// Keeps the old pixels where nothing is selected.
fn limited(old: &Surface, mut new: Surface, at: [i32; 2], selection: &Mask8) -> Surface {
    if (old.w, old.h) != (new.w, new.h) {
        return new;
    }
    let width = new.w as usize * 4;
    new.data.par_chunks_mut(width).zip(old.data.par_chunks(width)).enumerate().for_each(|(y, (n, o))| {
        let y = y as i32 + at[1];
        for (x, (n, o)) in n.chunks_exact_mut(4).zip(o.chunks_exact(4)).enumerate() {
            let x = x as i32 + at[0];
            let inside = x >= 0 && y >= 0 && (x as u32) < selection.w && (y as u32) < selection.h;
            let m = if inside { selection.get(x as u32, y as u32) as u32 } else { 0 };
            if m < 255 {
                let (wa, wb) = (o[3] as u32 * (255 - m), n[3] as u32 * m);
                let sum = wa + wb;
                for k in 0..3 {
                    n[k] = if sum == 0 { 0 } else { ((o[k] as u32 * wa + n[k] as u32 * wb + sum / 2) / sum) as u8 };
                }
                n[3] = ((sum + 127) / 255) as u8;
            }
        }
    });
    new
}

/// Changes the size with bilinear sampling. A reduced preview gets the size of its layer back.
pub fn resized(s: &Surface, w: u32, h: u32) -> Surface {
    if (s.w, s.h) == (w, h) || s.w == 0 || s.h == 0 {
        return s.clone_surface();
    }
    let mut out = Surface::blank(w, h);
    let (sw, sh) = (s.w as usize, s.h as usize);
    let (kx, ky) = (s.w as f32 / w as f32, s.h as f32 / h as f32);
    let place = |i: usize, k: f32, n: usize| {
        let p = ((i as f32 + 0.5) * k - 0.5).clamp(0.0, (n - 1) as f32);
        (p as usize, (p as usize + 1).min(n - 1), ((p - p.floor()) * 256.0) as u32)
    };
    let columns: Vec<_> = (0..w as usize).map(|x| place(x, kx, sw)).collect();
    out.data.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, line)| {
        let (y0, y1, fy) = place(y, ky, sh);
        for (o, &(x0, x1, fx)) in line.chunks_exact_mut(4).zip(&columns) {
            for k in 0..4 {
                let v = |x: usize, y: usize| s.data[(y * sw + x) * 4 + k] as u32;
                let a = v(x0, y0) * (256 - fx) + v(x1, y0) * fx;
                let b = v(x0, y1) * (256 - fx) + v(x1, y1) * fx;
                o[k] = ((a * (256 - fy) + b * fy + 32768) >> 16) as u8;
            }
        }
    });
    out
}

/// A copy with a long side of at most `side` pixels. Each pixel is the mean of an area.
pub fn reduced(s: &Surface, side: u32) -> Surface {
    let n = s.w.max(s.h).div_ceil(side.max(1)).max(1);
    if n == 1 {
        return s.clone_surface();
    }
    let (w, h) = ((s.w / n).max(1), (s.h / n).max(1));
    let mut out = Surface::blank(w, h);
    out.data.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, line)| {
        for (x, o) in line.chunks_exact_mut(4).enumerate() {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for sy in y as u32 * n..((y as u32 + 1) * n).min(s.h) {
                for sx in x as u32 * n..((x as u32 + 1) * n).min(s.w) {
                    let c = &s.data[(sy as usize * s.w as usize + sx as usize) * 4..][..4];
                    let a = c[3] as u32;
                    for k in 0..3 {
                        sum[k] += c[k] as u32 * a;
                    }
                    sum[3] += a;
                    count += 1;
                }
            }
            if sum[3] > 0 {
                for k in 0..3 {
                    o[k] = ((sum[k] + sum[3] / 2) / sum[3]) as u8;
                }
                o[3] = (sum[3] / count) as u8;
            }
        }
    });
    out
}

/// Limits how often a drag calculates a picture, so that a slow result does not delay the pointer.
#[derive(Default)]
pub struct Live {
    cost: Duration,
    done: Option<Instant>,
}

/// A calculation that needs less time can run for each change.
const FAST: Duration = Duration::from_millis(80);

impl Live {
    /// The last change of a gesture always runs. Before that, a slow calculation gets a pause.
    pub fn due(&self, phase: Edit) -> bool {
        phase == Edit::End || self.cost < FAST || self.done.is_none_or(|t| t.elapsed() > self.cost * 2)
    }

    pub fn time<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let start = Instant::now();
        let r = f();
        self.cost = start.elapsed();
        self.done = Some(Instant::now());
        r
    }

    pub fn cost(&self) -> Duration {
        self.cost
    }
}

/// The size of the pictures during a drag. It follows the time that a picture needs.
pub struct DragSize {
    side: u32,
    full: u32,
}

impl DragSize {
    pub fn new(full: u32) -> Self {
        Self { side: full.min(1600), full }
    }

    pub fn side(&self) -> u32 {
        self.side
    }

    /// Selects the size for the next picture.
    pub fn adapt(&mut self, cost: Duration) {
        let ms = cost.as_secs_f32() * 1000.0;
        if ms > 60.0 {
            self.side = ((self.side as f32 * (45.0 / ms).sqrt()) as u32).max(360.min(self.full));
        } else if ms < 20.0 {
            self.side = (self.side + self.side / 4).min(self.full);
        }
    }
}

/// The title line of a group that opens and closes. `reset` is present if a value of the group is not the default value.
pub fn group_head(ui: &Ui, key: &str, name: &str, open: bool, reset: Option<El>, toggle: impl Fn(&mut AppState) + 'static) -> El {
    let t = ui.t;
    row()
        .w(INNER)
        .h(size::HEADER_H)
        .gap(4.0)
        .items_center()
        .child(
            row()
                .key(key.to_string())
                .role("button")
                .h(size::HEADER_H)
                .grow(1.0)
                .gap(6.0)
                .items_center()
                .hit()
                .on_press(toggle)
                .child(icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 14.0).color(t.text3))
                .child(text(name.to_string()).font(TY_MED).color(t.text)),
        )
        .child(reset.unwrap_or_else(|| el().size(1.0, 1.0)))
}

/// The controls of a group below its title.
pub fn group_body() -> El {
    col().w(INNER).gap(8.0)
}

/// The button that sets a group back to its default values.
pub fn reset_btn(ui: &Ui, key: &str, name: &str, f: impl Fn(&mut AppState) + 'static) -> El {
    ui.icon_btn_sm(key.to_string(), &icons::RESET, name, Look::Idle).on_press(f)
}

/// A tool with its name, for a list of tools with two columns.
pub fn tool_cell(ui: &Ui, key: String, ic: &'static Icon, name: &str, on: bool, w: f32, f: impl Fn(&mut AppState) + 'static) -> El {
    let t = ui.t;
    row()
        .key(key)
        .role("radio")
        .w(w)
        .h(size::BUTTON_H)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(size::R_BUTTON)
        .fill(if on { t.selection } else { Color::TRANSPARENT })
        .hover(if on { t.selection } else { t.hover })
        .hit()
        .on_press(f)
        .child(icon(ic, 16.0).color(if on { t.text } else { t.text2 }))
        .child(text(measure::fit(name, w - 42.0, 12.0, 450.0)).font(TY).color(if on { t.text } else { t.text2 }))
}

/// Two columns of elements with a width of [`HALF`].
pub fn two_columns(cells: Vec<El>) -> El {
    let mut out = col().w(INNER).gap(4.0);
    let mut cells = cells.into_iter();
    while let Some(first) = cells.next() {
        let mut line = row().w(INNER).justify_between().child(first);
        if let Some(second) = cells.next() {
            line = line.child(second);
        }
        out = out.child(line);
    }
    out
}

pub const HALF: f32 = (INNER - 7.0) / 2.0;

/// The width of a list at the right side of its name.
pub const LIST: f32 = 184.0;

/// A name with a list of options. The open list pushes the next rows down, because the workspace scrolls.
pub fn choice(ui: &Ui, key: &str, name: &str, options: &[&str], current: usize, pick: impl Fn(&mut AppState, usize) + Clone + 'static) -> El {
    let options: Vec<String> = options.iter().map(|o| o.to_string()).collect();
    row().w(INNER).py(4.0).justify_between().child(row().h(size::FIELD_H).items_center().child(ui.label2(name))).child(ui.select_inline(
        key,
        &options,
        Some(current),
        LIST,
        pick,
    ))
}

/// A button with an icon. It has no effect and looks dim if `on` is false.
pub fn small_btn(ui: &Ui, key: &str, ic: &'static Icon, name: &str, on: bool, f: impl Fn(&mut AppState) + 'static) -> El {
    let b = ui.icon_btn(key.to_string(), ic, name, Look::enabled(on));
    if on { b.on_press(f) } else { b }
}

/// A line between two sections.
pub fn divider(ui: &Ui) -> El {
    col().w(INNER).py(12.0).child(ui.hr())
}

/// The picture of all layers without the active layer. Its visibility changes only during the calculation.
pub fn without_active(st: &mut AppState) -> Surface {
    let i = st.session().active_layer_idx();
    let s = st.session_mut();
    let was = s.doc.layers.get_mut(i).map(|l| std::mem::replace(&mut l.flags.visible, false));
    let out = s.composite_output();
    if let (Some(l), Some(was)) = (s.doc.layers.get_mut(i), was) {
        l.flags.visible = was;
    }
    out
}

/// The outline of a round brush at the pointer.
pub fn brush_ring(ui: &Ui, xf: &ViewXform, shape: Shape, diameter: f32) -> Shape {
    let Some(at) = ui.s.hover else { return shape };
    let r = (diameter * 0.5 * xf.zoom).max(1.5);
    handles::clear_line(shape, &handles::circle(at, r, (r.sqrt() * 6.0).clamp(16.0, 96.0) as usize), true)
}

/// Opens a workspace, or shows why it cannot open.
pub fn start<D: super::Dialog>(st: &mut AppState, make: impl FnOnce(&mut AppState) -> Result<D, String>) {
    // An open dialog can have a preview. The new workspace must see the document without it.
    st.cancel_dialog();
    match make(st) {
        Ok(d) => st.open_dialog(d),
        Err(e) => st.error(e),
    }
}

/// The showcase document with one flat picture layer, for tests.
#[cfg(test)]
pub fn picture() -> AppState {
    let mut st = AppState::new(true);
    flatten(&mut st);
    st
}

/// Changes the document to one flat picture layer, for scenes.
pub fn flatten(st: &mut AppState) {
    let flat = st.session().composite_output();
    let s = st.session_mut();
    s.doc.layers.truncate(1);
    s.doc.active_layer = 0;
    s.doc.has_selection = false;
    if let Some(l) = s.doc.layers.first_mut() {
        l.kind = LayerKind::Raster;
        l.name = b"Photo".to_vec();
        l.pixels = flat;
        l.has_pixels = true;
    }
    s.dirty = false;
    st.touch();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;

    #[test]
    fn a_slow_preview_gets_a_pause_and_the_last_change_always_runs() {
        let mut live = Live::default();
        assert!(live.due(Edit::Change));
        live.cost = Duration::from_millis(500);
        live.done = Some(Instant::now());
        assert!(!live.due(Edit::Change));
        assert!(live.due(Edit::End));
        let mut size = DragSize::new(6000);
        size.adapt(Duration::from_millis(400));
        assert!(size.side() < 800);
        for _ in 0..40 {
            size.adapt(Duration::from_millis(5));
        }
        assert_eq!(size.side(), 6000);
    }

    #[test]
    fn a_reduced_picture_keeps_its_colors_and_gets_its_size_back() {
        let s = Surface::new(301, 200, Rgba8::new(200, 40, 90, 255));
        let small = reduced(&s, 100);
        assert!(small.w <= 100 && small.h <= 100);
        assert_eq!(small.get_pixel(3, 3), Rgba8::new(200, 40, 90, 255));
        let big = resized(&small, 301, 200);
        assert_eq!((big.w, big.h), (301, 200));
        assert_eq!(big.get_pixel(300, 199), Rgba8::new(200, 40, 90, 255));
    }

    #[test]
    fn a_layer_that_cannot_change_gives_a_reason() {
        let mut st = AppState::new(true);
        let i = st.session().doc.layers.iter().position(|l| !l.has_pixels).unwrap();
        st.select_layer(i);
        assert!(Source::of(&st).is_err_and(|e| e.contains("no pixels")));
        st.select_layer(0);
        assert!(Source::of(&st).is_ok());
        st.session_mut().doc.layers[0].flags.locked_all = true;
        assert!(Source::of(&st).is_err_and(|e| e.contains("locked")));
    }

    #[test]
    fn a_selection_limits_the_preview() {
        let mut st = picture();
        let src = Source::of(&st).unwrap();
        let s = st.session_mut();
        s.doc.selection = Mask8::new(s.doc.w, s.doc.h, 0);
        s.doc.selection.set(5, 5, 255);
        s.doc.has_selection = true;
        src.show(&mut st, Surface::new(src.px.w, src.px.h, Rgba8::new(1, 2, 3, 255)));
        let l = &st.session().doc.layers[0].pixels;
        assert_eq!(l.get_pixel(5, 5), Rgba8::new(1, 2, 3, 255));
        assert_eq!(l.get_pixel(9, 9), src.px.get_pixel(9, 9));
        st.preview_cancel();
        assert_eq!(st.session().doc.layers[0].pixels.data, src.px.data);
    }
}
