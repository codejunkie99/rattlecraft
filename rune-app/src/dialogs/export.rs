//! The window for export.
//!
//! The window encodes the document with the real settings and reads the data again. So the preview shows each change that
//! the format makes, and the size of the file is exact. The same function writes the files, so there is no difference.

use std::cell::{Ref, RefCell};
use std::path::PathBuf;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::SaveRequest;
use rattlecraft_engine::studio5::params::ParamKind;
use rune::{Drag, El, ImageFilter, Phase, Pixels, SurfaceFit, TextEdit, Tx, WheelEvent, col, el, row, text};
use serde_json::{Map, Value, json};

use super::path::{
    Format, bytes_label, check_name, default_folder, edit_of, file_name, folder_field, folder_of, format_of, formats, stem, text_field,
};
use super::preferences::short_folder;
use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::render;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Edit, Look, Num, Ui, icons, measure};

const ID: &str = "file.export.exportAs";
/// Parameters that have their own control here, or that the window sets itself.
const OWN: [&str; 5] = ["format", "quality", "scale", "path", "matte"];
const FILLS: [&str; 3] = ["White", "Black", "Background"];
/// The preview may stop a slider for this time. After a slower one the window waits.
const FAST: Duration = Duration::from_millis(80);

const W: f32 = 828.0;
const H: f32 = 560.0;
const SIDE: f32 = 284.0;
const VIEW: [f32; 2] = [W - SIDE - 34.0, H - 40.0];

/// What the preview shows.
enum Shown {
    Picture(Surface),
    /// The engine writes this format, but does not read it. The preview shows the document.
    Document,
    Error(String),
}

#[derive(Clone, Copy)]
struct Size {
    percent: u32,
    on: bool,
}

pub struct Export {
    ext: &'static str,
    quality: u32,
    /// Transparent areas stay transparent, if the format can keep them.
    transparent: bool,
    fill: usize,
    sizes: Vec<Size>,
    /// The line of the list that the preview shows.
    shown: usize,
    /// Options that the engine describes, for example the resampling and the profile.
    options: Map<String, Value>,
    name: TextEdit,
    folder: TextEdit,
    /// `None` shows the complete picture.
    zoom: Option<f32>,
    offset: [f32; 2],
    /// The part of the current drag that the preview already followed.
    panned: [f32; 2],
    result: Shown,
    bytes: usize,
    /// Number of the result, so that the view knows when its picture is old.
    round: u64,
    has_transparent: bool,
    /// Existing files that the person must allow to replace.
    asked: Vec<PathBuf>,
    /// After a slow preview, the time of the next one.
    wait: Option<Instant>,
    #[allow(clippy::type_complexity)]
    pixels: RefCell<Option<((u64, u32, [u32; 4]), Pixels)>>,
}

/// The formats of this window. A project is not an export: Save as writes it.
fn choices() -> impl Iterator<Item = &'static Format> {
    formats().iter().filter(|f| f.ext != "rcraft")
}

fn suffix(percent: u32) -> String {
    if percent == 100 { String::new() } else { format!("@{}x", percent as f32 / 100.0) }
}

fn scaled(size: [u32; 2], percent: u32) -> [u32; 2] {
    size.map(|v| ((v as u64 * percent as u64 + 50) / 100).max(1) as u32)
}

pub fn open(st: &mut AppState) {
    if st.home {
        return;
    }
    let has_transparent = st.flat().data.chunks_exact(4).any(|p| p[3] < 255);
    let ext = if choices().any(|f| f.ext == "png") { "png" } else { choices().next().map_or("png", |f| f.ext) };
    let mut d = Export {
        ext,
        quality: 90,
        transparent: true,
        fill: 0,
        sizes: vec![Size { percent: 50, on: false }, Size { percent: 100, on: true }, Size { percent: 200, on: false }],
        shown: 1,
        options: Map::new(),
        name: TextEdit::new(stem(&st.session().title)),
        folder: TextEdit::new(default_folder(st).display().to_string()),
        zoom: None,
        offset: [0.0; 2],
        panned: [0.0; 2],
        result: Shown::Document,
        bytes: 0,
        round: 0,
        has_transparent,
        asked: Vec::new(),
        wait: None,
        pixels: RefCell::default(),
    };
    d.refresh(st.session());
    st.open_dialog(d);
}

/// Changes the settings and makes a new preview.
fn change(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut Export)) {
    if phase == Edit::Begin {
        return;
    }
    st.with_dialog::<Export>(|d, st| {
        f(d);
        d.asked.clear();
        // The last change of a gesture always gets a preview.
        if phase == Edit::End || d.wait.is_none_or(|t| Instant::now() >= t) {
            d.refresh(st.session());
        }
    });
}

/// A flat copy of the document on a color.
fn filled(s: &StudioSession, c: Rgba8) -> StudioSession {
    let mut picture = s.composite_output();
    for px in picture.data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for (v, m) in px[..3].iter_mut().zip([c.r, c.g, c.b]) {
            *v = ((*v as u32 * a + m as u32 * (255 - a) + 127) / 255) as u8;
        }
        px[3] = 255;
    }
    let mut flat = StudioSession::new_blank(s.title.clone(), s.doc.w, s.doc.h, c);
    flat.io = s.io.clone();
    // The copy keeps the color profile and the other values of the document. Its layer gets an id that the document does
    // not use, so that no value of an other layer changes it.
    flat.v5 = s.v5.clone();
    flat.doc.ppi = s.doc.ppi;
    let id = s.doc.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
    if let Some(l) = flat.doc.layers.first_mut() {
        l.id = id;
        l.pixels = picture;
    }
    flat
}

fn read_again(ext: &str, data: &[u8]) -> Shown {
    let mut s = StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    match s.open_bytes(&format!("export.{ext}"), data, None) {
        Ok(()) => Shown::Picture(s.composite_output()),
        Err(_) => Shown::Document,
    }
}

/// A part of the picture on squares that show where it is transparent.
fn cut(s: &Surface, [x0, y0, x1, y1]: [u32; 4], zoom: f32) -> Pixels {
    let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y as usize * s.w as usize + x as usize) * 4;
            let a = s.data[i + 3] as u32;
            let odd = ((x as f32 * zoom) as u32 / 8 + (y as f32 * zoom) as u32 / 8) % 2;
            let g = if odd == 0 { 138 } else { 107 };
            for c in 0..3 {
                out.push(((s.data[i + c] as u32 * a + g * (255 - a) + 127) / 255) as u8);
            }
            out.push(255);
        }
    }
    Pixels::from_rgba(x1 - x0, y1 - y0, out)
}

impl Export {
    fn format(&self) -> Format {
        format_of(self.ext).unwrap_or(formats()[0])
    }

    /// The sizes of the files. A format with layers has only the size of the document.
    fn percents(&self) -> Vec<u32> {
        if self.format().layers {
            return vec![100];
        }
        let mut v: Vec<u32> = self.sizes.iter().filter(|s| s.on).map(|s| s.percent).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    fn shown_percent(&self) -> u32 {
        if self.format().layers { 100 } else { self.sizes.get(self.shown).map_or(100, |s| s.percent) }
    }

    /// True if the file has no transparent areas, but the document has.
    fn fills(&self) -> bool {
        let f = self.format();
        self.has_transparent && !f.layers && !(f.alpha && self.transparent)
    }

    /// The options of the window as parameters for the engine.
    fn params(&self, percent: u32) -> Value {
        let mut params = self.options.clone();
        params.insert("format".into(), json!(self.ext));
        params.insert("quality".into(), json!(self.quality));
        params.insert("scale".into(), json!(percent));
        Value::Object(params)
    }

    fn encode(&self, s: &StudioSession, percent: u32) -> Result<Vec<u8>, String> {
        let params = self.params(percent);
        let request = SaveRequest { ext: self.ext, quality: self.quality as u8, scale_pct: percent, params: &params };
        if self.fills() {
            let color = [Rgba8::white(), Rgba8::new(0, 0, 0, 255), s.background][self.fill];
            filled(s, color).encode_document(&request)
        } else {
            s.encode_document(&request)
        }
    }

    fn refresh(&mut self, s: &StudioSession) {
        let start = Instant::now();
        (self.bytes, self.result) = match self.encode(s, self.shown_percent()) {
            Ok(data) => (data.len(), read_again(self.ext, &data)),
            Err(e) => (0, Shown::Error(e)),
        };
        self.round += 1;
        let used = start.elapsed();
        self.wait = (used > FAST).then(|| Instant::now() + used * 2);
    }

    /// The files that the window writes: path and size in percent.
    fn files(&self) -> Result<Vec<(PathBuf, u32)>, String> {
        let folder = folder_of(&self.folder.text);
        if !crate::platform::is_dir(&folder) {
            return Err("This folder does not exist. Choose another folder.".into());
        }
        let name = check_name(&self.name.text)?;
        let base = match name.rsplit_once('.') {
            Some((base, e)) if !base.is_empty() && format_of(e).is_some() => base.to_string(),
            _ => name,
        };
        let sizes = self.percents();
        if sizes.is_empty() {
            return Err("No size is on. Switch on at least one size.".into());
        }
        Ok(sizes.into_iter().map(|p| (folder.join(format!("{base}{}.{}", suffix(p), self.ext)), p)).collect())
    }

    // ---- Preview ----

    fn zoom_for(&self, size: [u32; 2]) -> f32 {
        // A small picture stays at its real size.
        self.zoom.unwrap_or_else(|| ((VIEW[0] - 24.0) / size[0] as f32).min((VIEW[1] - 24.0) / size[1] as f32).min(1.0))
    }

    fn picture_size(&self, doc: [u32; 2]) -> [u32; 2] {
        match &self.result {
            Shown::Picture(p) => [p.w.max(1), p.h.max(1)],
            _ => doc,
        }
    }

    /// Position and size of the picture in the preview.
    fn frame(&self, size: [u32; 2]) -> ([f32; 2], [f32; 2]) {
        let z = self.zoom_for(size);
        let dim = [size[0] as f32 * z, size[1] as f32 * z];
        let at = [0, 1].map(|i| {
            let middle = (VIEW[i] - dim[i]) * 0.5;
            if middle >= 0.0 { middle.round() } else { (middle + self.offset[i]).clamp(middle * 2.0, 0.0).round() }
        });
        (at, dim)
    }

    fn set_zoom(&mut self, z: Option<f32>, doc: [u32; 2]) {
        let size = self.picture_size(doc);
        let old = self.zoom_for(size);
        self.zoom = z.map(|z| z.clamp(0.05, 16.0));
        // The middle of the preview stays at its place.
        let k = self.zoom_for(size) / old;
        self.offset = self.offset.map(|v| v * k);
    }

    fn pan(&mut self, by: [f32; 2], doc: [u32; 2]) {
        let (_, dim) = self.frame(self.picture_size(doc));
        for i in 0..2 {
            let most = ((dim[i] - VIEW[i]) * 0.5).max(0.0);
            self.offset[i] = (self.offset[i] + by[i]).clamp(-most, most);
        }
    }

    fn preview(&self, ui: &Ui) -> El {
        let t = ui.t;
        let area = el().key("export-preview").size(VIEW[0], VIEW[1]).radius(size::R_BUTTON).clip_rounded(size::R_BUTTON).fill(t.stage);
        let document: Ref<'_, Surface>;
        let picture: &Surface = match &self.result {
            Shown::Picture(p) => p,
            Shown::Document => {
                document = ui.s.flat();
                &document
            }
            Shown::Error(e) => {
                return area.child(
                    col()
                        .absolute(24.0, VIEW[1] * 0.4)
                        .w(VIEW[0] - 48.0)
                        .gap(6.0)
                        .items_center()
                        .child(text(format!("The engine cannot write this document as {}.", self.format().name)).font(TY_MED).color(t.text))
                        .child(ui.paragraph(format!("{e} Choose another format or another size."), VIEW[0] - 120.0)),
                );
            }
        };
        if picture.w == 0 || picture.h == 0 {
            return area;
        }
        let size = [picture.w, picture.h];
        let z = self.zoom_for(size);
        let (at, dim) = self.frame(size);
        // From 100 % on, only the visible part goes to the screen.
        let part = if z >= 1.0 {
            let from = [0, 1].map(|i| (-at[i] / z).floor().max(0.0) as u32);
            let to = [0, 1].map(|i| (((VIEW[i] - at[i]) / z).ceil().max(1.0) as u32).min(size[i]));
            [from[0].min(size[0] - 1), from[1].min(size[1] - 1), to[0].max(from[0].min(size[0] - 1) + 1), to[1].max(from[1].min(size[1] - 1) + 1)]
        } else {
            [0, 0, size[0], size[1]]
        };
        let key = (self.round, z.to_bits(), part);
        let mut cache = self.pixels.borrow_mut();
        if cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let px = if z >= 1.0 {
                cut(picture, part, z)
            } else {
                // Two pixels for each point, for screens with a high resolution.
                let fine = [0, 1].map(|i| ((dim[i] * 2.0).round() as u32).clamp(1, size[i]));
                render::to_pixels(render::thumbnail(picture, [0, 0], size, fine))
            };
            *cache = Some((key, px));
        }
        let Some((_, px)) = cache.as_ref() else { return area };
        let (place, shown) = if z >= 1.0 {
            ([at[0] + part[0] as f32 * z, at[1] + part[1] as f32 * z], [(part[2] - part[0]) as f32 * z, (part[3] - part[1]) as f32 * z])
        } else {
            (at, dim)
        };
        area.child(el().absolute(place[0], place[1]).size(shown[0], shown[1]).pixels_fit(px, SurfaceFit::Fill).image_filter(if z > 1.0 {
            ImageFilter::Nearest
        } else {
            ImageFilter::Linear
        }))
        .hit()
        .on_drag(|st: &mut AppState, d: &mut Drag, _: &mut Tx| {
            let (moved, doc) = ([d.dx, d.dy], st.doc_size());
            st.with_dialog::<Export>(|e, _| {
                if d.phase == Phase::Down {
                    e.panned = [0.0; 2];
                }
                let by = [moved[0] - e.panned[0], moved[1] - e.panned[1]];
                e.panned = moved;
                e.pan(by, doc);
            });
        })
        .on_wheel(|st: &mut AppState, w: WheelEvent, _: &mut Tx| {
            let doc = st.doc_size();
            st.with_dialog::<Export>(|e, _| {
                let z = e.zoom_for(e.picture_size(doc)) * (w.dy * 0.002).exp();
                e.set_zoom(Some(z), doc);
            });
            true
        })
    }

    /// The line below the preview: zoom at the left side, size of the file at the right side.
    fn facts(&self, ui: &Ui) -> El {
        let t = ui.t;
        let doc = ui.s.doc_size();
        let size = self.picture_size(scaled(doc, self.shown_percent()));
        let z = self.zoom_for(size);
        let zoom = |key: &str, ic: &'static rune::Icon, name: &str, k: f32| {
            ui.icon_btn_sm(key, ic, name, Look::Idle).on_press(move |st: &mut AppState| {
                let doc = st.doc_size();
                st.with_dialog::<Export>(|e, _| {
                    let z = e.zoom_for(e.picture_size(doc)) * k;
                    e.set_zoom(Some(z), doc);
                });
            })
        };
        let set = |key: &'static str, label: &str, to: Option<f32>| {
            row()
                .key(key)
                .role("button")
                .h(24.0)
                .w((measure::ty(label) + 16.0).ceil())
                .radius(size::R_FIELD)
                .center()
                .fill(if self.zoom == to { t.press } else { rune::Color::TRANSPARENT })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    let doc = st.doc_size();
                    st.with_dialog::<Export>(|e, _| e.set_zoom(to, doc));
                })
                .child(text(label.to_string()).font(TY).color(t.text2))
        };
        let weight = if self.bytes == 0 { "No file".to_string() } else { bytes_label(self.bytes) };
        row()
            .w(VIEW[0])
            .h(28.0)
            .items_center()
            .justify_between()
            .child(
                row()
                    .gap(4.0)
                    .items_center()
                    .child(zoom("export-zoom-out", &icons::MINUS, "Zoom out", 0.5))
                    .child(row().w(48.0).h(24.0).center().child(text(format!("{:.0} %", z * 100.0)).font(TY).color(t.text)))
                    .child(zoom("export-zoom-in", &icons::PLUS, "Zoom in", 2.0))
                    .child(set("export-fit", "Fit", None))
                    .child(set("export-real", "100 %", Some(1.0))),
            )
            .child(
                row()
                    .key("export-bytes")
                    .gap(10.0)
                    .items_center()
                    .child(text(format!("{} × {} px", size[0], size[1])).font(TY).color(t.text2))
                    .child(text(weight).font(TY_SEMI).color(t.text)),
            )
    }

    // ---- Settings ----

    fn size_row(&self, ui: &Ui, i: usize, s: Size) -> El {
        let t = ui.t;
        let [w, h] = scaled(ui.s.doc_size(), s.percent);
        let color = if s.on { t.text2 } else { t.text3 };
        let switch = row()
            .key(format!("export-size-on-{i}"))
            .role("switch")
            .size(32.0, 24.0)
            .items_center()
            .hit()
            .help("Write a file with this size")
            .child(ui.switch(s.on))
            .on_press(move |st: &mut AppState| change(st, Edit::End, |d| d.sizes[i].on ^= true));
        let field = ui.num_field(
            &format!("export-size-{i}"),
            "",
            Num::new(s.percent as f32, 1.0, 1000.0, "%").step(5.0, 0),
            64.0,
            move |st: &mut AppState, v, phase| {
                change(st, phase, |d| {
                    d.sizes[i].percent = v.round().clamp(1.0, 1000.0) as u32;
                    d.shown = i;
                });
            },
        );
        let mut line = row()
            .w(SIDE)
            .h(32.0)
            .gap(6.0)
            .items_center()
            .child(switch)
            .child(field)
            .child(row().w(46.0).child(text(measure::fit(&suffix(s.percent), 46.0, 11.0, 450.0)).font(TY_SMALL).color(color)))
            .child(ui.spacer())
            .child(text(format!("{w} × {h}")).font(TY_SMALL).color(color))
            .child(
                ui.icon_btn_sm(format!("export-show-{i}"), &icons::EYE, "Show this size in the preview", Look::on(self.shown == i))
                    .on_press(move |st: &mut AppState| change(st, Edit::End, |d| d.shown = i)),
            );
        if self.sizes.len() > 1 {
            line = line.child(ui.icon_btn_sm(format!("export-remove-{i}"), &icons::CLOSE, "Remove this size", Look::Idle).on_press(
                move |st: &mut AppState| {
                    change(st, Edit::End, |d| {
                        if d.sizes.len() > 1 && i < d.sizes.len() {
                            d.sizes.remove(i);
                            d.shown = if d.shown > i { d.shown - 1 } else { d.shown.min(d.sizes.len() - 1) };
                        }
                    });
                },
            ));
        }
        line
    }

    fn settings(&self, ui: &Ui) -> El {
        let t = ui.t;
        let f = self.format();
        let list: Vec<&'static Format> = choices().collect();
        let names: Vec<String> = list.iter().map(|f| f.name.to_string()).collect();
        let current = list.iter().position(|g| g.ext == self.ext);
        let label = |s: &str| row().h(22.0).items_center().child(text(s.to_string()).font(TY).color(t.text2));
        let mut c = col().w(SIDE).gap(4.0).child(label("Format")).child(ui.select_inline(
            "export-format",
            &names,
            current,
            SIDE,
            move |st: &mut AppState, i| {
                let ext = list[i].ext;
                change(st, Edit::End, |d| d.ext = ext);
            },
        ));
        if f.quality {
            let n = Num::new(self.quality as f32, 1.0, 100.0, "");
            c = c.child(ui.slider("export-quality", "Quality", n, 90.0, SIDE, |st: &mut AppState, v, phase| {
                change(st, phase, |d| d.quality = v.round().clamp(1.0, 100.0) as u32)
            }));
        }
        if self.has_transparent && !f.layers {
            if f.alpha {
                c = c.child(ui.switch_row("export-transparent", "Keep transparent areas", self.transparent, |st: &mut AppState, on| {
                    change(st, Edit::End, |d| d.transparent = on)
                }));
            }
            if self.fills() {
                c = c.child(label("Fill transparent areas with")).child(ui.segmented(
                    "export-fill",
                    &FILLS,
                    self.fill,
                    SIDE,
                    |st: &mut AppState, i| change(st, Edit::End, |d| d.fill = i),
                ));
            }
        }
        if f.layers {
            c = c.child(ui.gap(4.0)).child(ui.paragraph(format!("{} keeps the layers and the size of the document.", f.name), SIDE));
        } else {
            let more = self.sizes.len() < 8;
            let add = ui.icon_btn_sm("export-add-size", &icons::PLUS, "Add a size", Look::enabled(more));
            let add = if more {
                add.on_press(|st: &mut AppState| {
                    change(st, Edit::End, |d| {
                        let largest = d.sizes.iter().map(|s| s.percent).max().unwrap_or(0);
                        d.sizes.push(Size { percent: (largest + 100).min(1000), on: true });
                    });
                })
            } else {
                add
            };
            c = c
                .child(ui.gap(4.0))
                .child(row().w(SIDE).h(28.0).items_center().justify_between().child(text("Sizes").font(TY_MED).color(t.text)).child(add));
            for (i, s) in self.sizes.iter().enumerate() {
                c = c.child(self.size_row(ui, i, *s));
            }
        }
        c.child(self.engine_options(ui))
            .child(ui.gap(4.0))
            .child(ui.section("File"))
            .child(text_field(ui, "export-name", &self.name, "File name", SIDE, |st| edit_of(st, |d: &mut Export| &mut d.name)))
            .child(ui.gap(4.0))
            .child(folder_field(ui, "export-folder", &self.folder, "Folder", SIDE, |d: &mut Export| &mut d.folder))
            .child(ui.gap(8.0))
    }

    /// Options that the engine describes for the command. The window shows an option only if the engine has it.
    fn engine_options(&self, ui: &Ui) -> El {
        let mut c = col().w(SIDE).gap(4.0);
        let scales = self.percents().iter().any(|p| *p != 100) || self.shown_percent() != 100;
        for p in commands::params(ID) {
            if OWN.contains(&p.key) || p.key == "resampling" && !scales {
                continue;
            }
            let key = p.key;
            match p.kind {
                ParamKind::Bool { default } => {
                    let on = self.options.get(key).and_then(Value::as_bool).unwrap_or(default);
                    c = c.child(ui.switch_row(format!("export-{key}"), p.label, on, move |st: &mut AppState, on| {
                        change(st, Edit::End, |d| {
                            d.options.insert(key.into(), json!(on));
                        });
                    }));
                }
                ParamKind::Choice { options, default } => {
                    let names: Vec<String> = options.iter().map(|o| spoken(o)).collect();
                    let value = self.options.get(key).and_then(Value::as_str);
                    let current = options.iter().position(|o| Some(*o) == value).unwrap_or(default);
                    c = c.child(row().h(22.0).items_center().child(ui.label2(p.label))).child(ui.select_inline(
                        &format!("export-{key}"),
                        &names,
                        Some(current),
                        SIDE,
                        move |st: &mut AppState, i| {
                            change(st, Edit::End, |d| {
                                d.options.insert(key.into(), json!(options[i]));
                            });
                        },
                    ));
                }
                _ => {}
            }
        }
        c
    }
}

/// The name of an option in words: `bicubicSharper` becomes "Bicubic sharper".
pub(super) fn spoken(key: &str) -> String {
    let mut out = String::new();
    for (i, c) in key.chars().enumerate() {
        match c {
            '-' | '_' => out.push(' '),
            c if i == 0 => out.extend(c.to_uppercase()),
            c if c.is_uppercase() => {
                // Letters of a short name, for example "RGB", stay together.
                if !out.ends_with(|p: char| p.is_uppercase()) || key.chars().nth(i + 1).is_some_and(char::is_lowercase) && i > 1 {
                    out.push(' ');
                }
                if key.chars().nth(i + 1).is_some_and(char::is_lowercase) { out.extend(c.to_lowercase()) } else { out.push(c) }
            }
            c => out.push(c),
        }
    }
    out
}

impl Dialog for Export {
    fn title(&self, _st: &AppState) -> String {
        "Export".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: H }
    }

    fn view(&self, ui: &Ui) -> El {
        el().size(W, H)
            .child(self.preview(ui).absolute(0.0, 0.0))
            .child(self.facts(ui).absolute(0.0, H - 32.0))
            .child(col().key("export-settings").absolute(W - SIDE - 12.0, 0.0).size(SIDE + 12.0, H).scroll(scroll()).child(self.settings(ui)))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let t = ui.t;
        let note = match (self.asked.as_slice(), self.files()) {
            ([one], _) => format!("{} exists already. Replace it?", measure::fit_middle(&file_name(one), 300.0, 12.0, 500.0)),
            ([_, ..], _) => format!("{} files exist already. Replace them?", self.asked.len()),
            (_, Ok(files)) => {
                let folder = short_folder(&folder_of(&self.folder.text));
                let what = if let [(one, _)] = files.as_slice() { file_name(one) } else { format!("{} files", files.len()) };
                return Some(ui.hint(measure::fit_middle(&format!("{what} in {folder}"), W - 220.0, 11.0, 450.0)));
            }
            (_, Err(e)) => return Some(text(measure::fit(&e, W - 220.0, 12.0, 450.0)).font(TY).color(t.danger)),
        };
        Some(
            row()
                .key("export-replace")
                .gap(8.0)
                .items_center()
                .child(ui.icon(&icons::WARNING, 14.0, t.danger))
                .child(text(note).font(TY_MED).color(t.text)),
        )
    }

    fn confirm_label(&self) -> &str {
        if self.asked.is_empty() { "Export" } else { "Replace" }
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        !matches!(self.result, Shown::Error(_)) && self.files().is_ok()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let files = match self.files() {
            Ok(f) => f,
            Err(e) => {
                st.error(e);
                return false;
            }
        };
        let own = |p: &PathBuf| st.session().path.as_ref() == Some(p);
        // A copy with less data must not replace the only complete file.
        let complete = |percent: u32| !self.fills() && st.session().fits_file(self.ext, &self.params(percent));
        if files.iter().any(|(p, percent)| own(p) && !complete(*percent)) {
            st.error("This is the file of the document. Choose another name, so that no data is lost.");
            return false;
        }
        let exist: Vec<PathBuf> = files.iter().map(|(p, _)| p.clone()).filter(|p| crate::platform::exists(p)).collect();
        if exist.iter().any(|p| !self.asked.contains(p)) {
            self.asked = exist;
            return false;
        }
        let mut total = 0;
        for (path, percent) in &files {
            let s = st.session();
            match self.encode(s, *percent).and_then(|data| s.io.write(path, &data).map(|_| data.len())) {
                Ok(n) => total += n,
                Err(e) => {
                    st.error(format!("{} is not written. {e}", file_name(path)));
                    return false;
                }
            }
        }
        st.info(match files.as_slice() {
            [(one, _)] => format!("Exported {} ({})", file_name(one), bytes_label(total)),
            _ => format!("Exported {} files to {} ({})", files.len(), short_folder(&folder_of(&self.folder.text)), bytes_label(total)),
        });
        true
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn at(st: &mut AppState, f: fn(&mut Export)) {
        st.settings.folder = Some(super::path::sample_folder("scene").display().to_string());
        open(st);
        change(st, Edit::End, f);
    }
    vec![
        ("export", |st| at(st, |_| {})),
        ("export-jpeg", |st| {
            at(st, |d| {
                (d.ext, d.quality) = ("jpg", 12);
                d.zoom = Some(2.0);
            })
        }),
        ("export-sizes", |st| {
            // A document with transparent areas.
            if let Some(l) = st.session_mut().doc.layers.first_mut() {
                l.flags.visible = false;
            }
            st.touch();
            at(st, |d| d.sizes.iter_mut().for_each(|s| s.on = true));
        }),
        ("export-formats", |st| {
            at(st, |_| {});
            st.controls.open_select = Some("export-format".into());
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document with one half that is transparent, and the window for it.
    fn state(name: &str) -> (AppState, PathBuf) {
        let dir = super::super::path::sample_folder(name);
        for f in std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().is_file()) {
            std::fs::remove_file(f.path()).unwrap();
        }
        let mut st = AppState::new(true);
        let mut s = StudioSession::new_blank("Half", 40, 20, Rgba8::transparent());
        for y in 0..20 {
            for x in 0..20 {
                let i = (y * 40 + x) * 4;
                s.doc.layers[0].pixels.data[i..i + 4].copy_from_slice(&[(x * 12) as u8, (y * 12) as u8, 90, 255]);
            }
        }
        s.dirty = false;
        st.add_doc(s);
        st.settings.folder = Some(dir.display().to_string());
        open(&mut st);
        (st, dir)
    }

    fn shown(st: &AppState) -> &Surface {
        match &st.dialog_ref::<Export>().unwrap().result {
            Shown::Picture(p) => p,
            _ => panic!("no picture"),
        }
    }

    fn read(p: PathBuf) -> StudioSession {
        let mut s = StudioSession::new_blank("", 1, 1, Rgba8::transparent());
        s.open_path(p).unwrap();
        s
    }

    #[test]
    fn the_preview_is_the_encoded_picture() {
        let (mut st, _) = state("export-preview");
        assert_eq!((shown(&st).w, shown(&st).h, shown(&st).get_pixel(30, 5).a), (40, 20, 0));
        change(&mut st, Edit::End, |d| (d.ext, d.quality) = ("jpg", 95));
        let large = st.dialog_ref::<Export>().unwrap().bytes;
        let p = shown(&st).get_pixel(30, 5);
        assert!(p.a == 255 && p.r > 240 && p.g > 240, "the fill is white");
        change(&mut st, Edit::End, |d| d.quality = 5);
        assert!(st.dialog_ref::<Export>().unwrap().bytes < large);
        change(&mut st, Edit::End, |d| (d.ext, d.shown) = ("png", 2));
        assert_eq!((shown(&st).w, shown(&st).h), (80, 40));
    }

    #[test]
    fn export_writes_one_file_for_each_size_and_changes_no_document() {
        let (mut st, dir) = state("export-files");
        change(&mut st, Edit::End, |d| d.sizes.iter_mut().for_each(|s| s.on = true));
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        for (name, w) in [("Half@0.5x.png", 20), ("Half.png", 40), ("Half@2x.png", 80)] {
            assert_eq!(read(dir.join(name)).doc.w, w, "{name}");
        }
        let s = st.session();
        assert_eq!((s.dirty, s.path.is_none(), s.past.len()), (false, true, 0));
    }

    #[test]
    fn a_fill_removes_transparent_areas_also_from_a_png() {
        let (mut st, dir) = state("export-fill");
        change(&mut st, Edit::End, |d| (d.transparent, d.fill) = (false, 1));
        st.confirm_dialog();
        let p = read(dir.join("Half.png")).composite_output().get_pixel(30, 5);
        assert_eq!((p.r, p.g, p.b, p.a), (0, 0, 0, 255));
    }

    #[test]
    fn an_existing_file_needs_a_second_answer_and_cancel_writes_nothing() {
        let (mut st, dir) = state("export-replace");
        let file = dir.join("Half.png");
        std::fs::write(&file, b"old").unwrap();
        st.confirm_dialog();
        assert_eq!(st.dialog.as_ref().unwrap().confirm_label(), "Replace");
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        st.cancel_dialog();
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        open(&mut st);
        st.confirm_dialog();
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(read(file).doc.w, 40);
    }

    #[test]
    fn a_wrong_folder_or_no_size_cannot_be_exported() {
        let (mut st, _) = state("export-wrong");
        change(&mut st, Edit::End, |d| d.sizes.iter_mut().for_each(|s| s.on = false));
        assert!(!st.dialog.as_ref().unwrap().can_confirm(&st));
        change(&mut st, Edit::End, |d| {
            d.sizes[1].on = true;
            d.folder.text = "/no/such/folder".into();
        });
        assert!(!st.dialog.as_ref().unwrap().can_confirm(&st));
    }

    #[test]
    fn the_zoom_keeps_the_picture_in_the_preview() {
        let (mut st, _) = state("export-zoom");
        let doc = st.doc_size();
        st.with_dialog::<Export>(|d, _| {
            d.set_zoom(Some(16.0), doc);
            d.pan([1e6, -1e6], doc);
            let (at, dim) = d.frame([40, 20]);
            assert!(at[0] <= 0.0 && at[0] + dim[0] >= VIEW[0], "{at:?} {dim:?}");
            d.set_zoom(None, doc);
            assert_eq!(d.zoom_for([40, 20]), 1.0);
        });
    }

    #[test]
    fn option_names_are_words() {
        assert_eq!(spoken("bicubicSharper"), "Bicubic sharper");
        assert_eq!(spoken("lanczos3"), "Lanczos3");
        assert_eq!(spoken("nearest-neighbor"), "Nearest neighbor");
    }
}
