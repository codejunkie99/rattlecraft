//! The end-to-end test of the complete window. It works like a person: with the pointer, the keys and the menus.
//!
//! The test has many steps, and each step runs also when an earlier step fails. One run shows all problems.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::doc::{Layer, LayerKind};
use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::motion::model::Timeline;
use rattlecraft_engine::studio5::project::clipboard::Clipboard;
use rune::clipboard::{MemoryClipboard, memory};
use rune::{ClipboardContent, ClipboardImage, Env, Key, KeyEvent, MagnifyEvent, Mods, PointerKind, PointerMetrics, Runtime, WheelEvent};
use serde_json::{Value, json};

use crate::app::AppState;
use crate::panels::{Lower, Panel, timeline};
use crate::tools::{GROUPS, Tool};
use crate::ui::tokens::Palette;
use crate::{commands, keymap, scenes, shell};

struct App {
    rt: Runtime<AppState>,
    dir: PathBuf,
    /// The clipboard of the system.
    clipboard: MemoryClipboard,
    /// The pen that draws. `None` is the mouse.
    pen: Option<PointerMetrics>,
}

const CMD: Mods = Mods { cmd: true, ctrl: true, ..Mods::NONE };
const NONE: Mods = Mods::NONE;

impl App {
    /// The window with the sample document.
    fn new(dir: &Path) -> Self {
        Self::with(dir, AppState::new(true))
    }

    /// The window with a small white document. Slow commands are fast on it.
    fn small(dir: &Path) -> Self {
        Self::with(dir, AppState::with_document(true, small_document()))
    }

    fn with(dir: &Path, mut s: AppState) -> Self {
        for d in &mut s.docs {
            d.session.io = IoPolicy::confined(dir, dir).expect("the folder of the test exists");
        }
        let mut rt = Runtime::new(s, shell::view, (1440.0, 900.0), Env { system_dark: true, scale: 1.0 });
        let clipboard = memory();
        rt.use_clipboard(&clipboard);
        rt.frame(0.0);
        Self { rt, dir: dir.to_path_buf(), clipboard, pen: None }
    }

    fn frame(&mut self) {
        self.rt.frame(1.0 / 60.0);
    }

    /// The state for a direct change. The next frame shows it.
    fn st(&mut self) -> &mut AppState {
        self.rt.invalidate();
        &mut self.rt.state
    }

    fn s(&self) -> &StudioSession {
        self.rt.state.session()
    }

    fn layer(&self) -> &Layer {
        self.rt.state.active_layer().expect("a layer is active")
    }

    fn steps(&self) -> usize {
        self.s().past.len()
    }

    fn picture(&self) -> Vec<u8> {
        self.s().composite_rgba().data
    }

    fn click(&mut self, key: &str) {
        let (x, y) = self.rt.find(key).unwrap_or_else(|| panic!("the element {key:?} is not in the window"));
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
    }

    fn has(&self, key: &str) -> bool {
        self.rt.find(key).is_some()
    }

    fn chord(&mut self, key: Key, mods: Mods) {
        let ev = KeyEvent { key, mods };
        self.rt.update(|s, tx| {
            keymap::on_key(s, &ev, tx);
        });
        self.frame();
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.chord(Key::Text(c.to_string()), NONE);
        }
    }

    /// Moves the pointer along points of the document with the button down.
    fn drag(&mut self, points: &[[f32; 2]]) {
        let (r, xf) = (shell::stage_rect(&self.rt.state), self.rt.state.xform());
        let at: Vec<(f32, f32)> = points.iter().map(|p| xf.to_stage(*p)).map(|p| (r.x + p[0], r.y + p[1])).collect();
        let kind = if self.pen.is_some() { PointerKind::Pen } else { PointerKind::Mouse };
        self.rt.pointer_move_with(at[0].0, at[0].1, kind, 1, self.pen);
        self.rt.pointer_down_with(at[0].0, at[0].1, kind, 1, self.pen);
        for p in &at[1..] {
            self.rt.pointer_move_with(p.0, p.1, kind, 1, self.pen);
        }
        let last = at[at.len() - 1];
        self.rt.pointer_up_with(last.0, last.1, kind, 1, self.pen);
        self.frame();
    }

    fn press(&mut self, p: [f32; 2]) {
        self.drag(&[p]);
    }

    /// Selects a tool with the rail. A press on the active tool opens the list of its group.
    fn tool(&mut self, tool: Tool) {
        if self.rt.state.tools.tool == tool {
            return;
        }
        let shown = self.rt.state.tools.shown(tool.group());
        self.click(&format!("tool-{shown:?}"));
        if shown != tool {
            let pick = format!("pick-{tool:?}");
            if !self.has(&pick) {
                self.click(&format!("tool-{shown:?}"));
            }
            self.click(&pick);
        }
        assert_eq!(self.rt.state.tools.tool, tool);
    }

    /// Runs a command with the menu bar. Submenus open under the pointer.
    fn menu(&mut self, menu: &str, id: &str) {
        self.click(&format!("menu-{menu}"));
        let key = format!("cmd-{id}");
        let hover = |app: &mut App, k: String| {
            app.rt.find(&k).map(|(x, y)| {
                app.rt.pointer_move(x, y);
                app.frame();
            })
        };
        'open: for i in 0..60 {
            if self.has(&key) {
                break;
            }
            if hover(self, format!("mi-0-{i}")).is_none() {
                continue;
            }
            for j in 0..60 {
                if self.has(&key) {
                    break 'open;
                }
                let _ = hover(self, format!("mi-1-{j}"));
            }
        }
        self.click(&key);
        assert!(!self.rt.state.menu.is_open(), "{id}: the menu stays open");
    }

    fn run(&mut self, id: &str, params: Value) {
        self.rt.update(|s, _| {
            s.run(id, params);
        });
        self.frame();
    }

    fn engine(&mut self, id: &str, params: Value) -> Value {
        let mut result = Err("the runtime does not run the change".to_string());
        self.rt.update(|s, _| {
            result = s.session_mut().dispatch(id, &params);
            s.touch();
        });
        self.frame();
        result.unwrap_or_else(|e| panic!("{id}: {e}"))
    }

    fn dialog(&self) -> bool {
        self.rt.state.dialog.is_some()
    }

    fn ok(&mut self) {
        assert!(self.dialog(), "no dialog is open");
        self.rt.update(|s, _| {
            s.confirm_dialog();
        });
        self.frame();
        assert!(!self.dialog(), "the dialog stays open: {:?}", self.messages());
    }

    fn escape(&mut self) {
        self.chord(Key::Escape, NONE);
    }

    fn messages(&self) -> Vec<String> {
        self.rt.state.toasts.iter().map(|t| t.text.clone()).collect()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

fn small_document() -> StudioSession {
    let mut s = StudioSession::new_blank("Small", 96, 64, Rgba8::white());
    let _ = s.dispatch("layer.new.layer", &json!({}));
    let idx = s.active_layer_idx();
    // A disc with a soft gradient gives the filters edges and colors.
    for y in 0..64u32 {
        for x in 0..96u32 {
            let d = ((x as f32 - 48.0).powi(2) + (y as f32 - 32.0).powi(2)).sqrt();
            if d < 24.0 {
                s.doc.layers[idx].pixels.set_pixel(x, y, Rgba8::new(40 + x as u8 * 2, 60 + y as u8 * 2, 200 - x as u8, 255));
            }
        }
    }
    s.past.clear();
    s.dirty = false;
    s
}

type Step = (&'static str, fn(&mut App));

/// The steps of the scenario. Each step gets a new window.
const STEPS: &[Step] = &[
    ("layers with menus and keys", |a| {
        let n = a.s().doc.layers.len();
        a.menu("Layer", "layer.new.layer");
        assert_eq!(a.s().doc.layers.len(), n + 1);
        a.menu("Layer", "layer.duplicateLayer");
        assert_eq!(a.s().doc.layers.len(), n + 2);
        a.menu("Layer", "layer.layerMask.revealAll");
        assert!(a.layer().has_mask);
        let clipped = a.layer().flags.clipped;
        a.run("layer.clippingMask", json!({}));
        assert_ne!(a.layer().flags.clipped, clipped);
        a.menu("Layer", "layer.mergeDown");
        assert_eq!(a.s().doc.layers.len(), n + 1);
        a.menu("Edit", "edit.undo");
        a.chord(Key::Command('z'), CMD);
        a.chord(Key::Command('z'), CMD);
        assert!(!a.layer().has_mask);
        a.chord(Key::Command('z'), Mods { shift: true, ..CMD });
        assert!(a.layer().has_mask);
    }),
    ("painting tools change pixels and make one step for each stroke", |a| {
        a.menu("Layer", "layer.new.layer");
        let line = [[200.0, 150.0], [300.0, 220.0], [420.0, 260.0], [520.0, 300.0]];
        for (i, tool) in [Tool::Brush, Tool::Pencil, Tool::MixerBrush, Tool::PatternStamp].into_iter().enumerate() {
            a.tool(tool);
            let (n, before) = (a.steps(), a.layer().pixels.data.clone());
            // Each stroke has its own place, because a stroke that changes no pixel makes no undo step.
            a.drag(&line.map(|p| [p[0], p[1] + i as f32 * 60.0]));
            assert_eq!(a.steps(), n + 1, "{tool:?} makes one undo step");
            assert_ne!(a.layer().pixels.data, before, "{tool:?} changes pixels");
        }
        for tool in [Tool::Smudge, Tool::Blur, Tool::Sharpen, Tool::Dodge, Tool::Burn, Tool::Sponge, Tool::ColorReplace, Tool::Eraser] {
            a.tool(tool);
            let n = a.steps();
            a.drag(&line);
            assert!(a.steps() <= n + 1, "{tool:?} makes one undo step");
        }
        // The stroke of the pencil still has its pixels.
        let before = a.layer().pixels.data.clone();
        a.tool(Tool::Eraser);
        a.drag(&line.map(|p| [p[0], p[1] + 60.0]));
        assert_ne!(a.layer().pixels.data, before, "the eraser changes pixels");
        a.chord(Key::Command('z'), CMD);
        assert_eq!(a.layer().pixels.data, before);
    }),
    ("source tools: clone, heal, patch, red eye, history", |a| {
        a.st().select_layer(0);
        for tool in [Tool::SpotHeal, Tool::HealBrush, Tool::CloneStamp, Tool::Patch, Tool::RedEye, Tool::HistoryBrush, Tool::ArtHistory] {
            a.tool(tool);
            a.drag(&[[300.0, 200.0]]);
            a.drag(&[[420.0, 240.0], [440.0, 250.0], [470.0, 270.0]]);
            a.escape();
        }
    }),
    ("move, nudge and view", |a| {
        a.menu("Layer", "layer.new.layer");
        a.st().set_tool(Tool::Brush);
        a.drag(&[[300.0, 200.0], [340.0, 240.0]]);
        a.tool(Tool::Move);
        a.st().tools.move_.auto_select = false;
        a.drag(&[[320.0, 220.0], [360.0, 250.0]]);
        assert!(a.layer().offset_x > 20 && a.layer().offset_y > 10, "{} {}", a.layer().offset_x, a.layer().offset_y);
        a.tool(Tool::Zoom);
        let z = a.st().doc_view().zoom;
        a.press([400.0, 300.0]);
        assert!(a.st().doc_view().zoom > z);
        a.tool(Tool::Hand);
        let c = a.st().doc_view().center;
        a.drag(&[[400.0, 300.0], [350.0, 260.0]]);
        assert_ne!(a.st().doc_view().center, c);
        a.chord(Key::Command('0'), CMD);
        a.chord(Key::Command('1'), CMD);
        assert_eq!(a.st().doc_view().zoom, 1.0);
    }),
    ("selections", |a| {
        a.tool(Tool::RectMarquee);
        a.drag(&[[100.0, 100.0], [300.0, 260.0]]);
        assert!(a.s().doc.has_selection);
        assert_eq!((a.s().doc.selection.get(200, 180), a.s().doc.selection.get(50, 50)), (255, 0));
        // A drag inside the selection and the arrow keys move the outline.
        a.drag(&[[200.0, 180.0], [260.0, 200.0]]);
        a.chord(Key::Right, Mods { shift: true, ..NONE });
        let corners = |a: &App| [[172, 122], [168, 122], [367, 278], [372, 278]].map(|[x, y]| a.s().doc.selection.get(x, y));
        assert_eq!(corners(a), [255, 0, 255, 0]);
        a.chord(Key::Command('z'), CMD);
        a.chord(Key::Command('z'), CMD);
        assert_eq!((a.s().doc.selection.get(105, 105), a.s().doc.selection.get(365, 275)), (255, 0));
        a.menu("Select", "select.inverse");
        assert_eq!(a.s().doc.selection.get(200, 180), 0);
        a.chord(Key::Command('d'), CMD);
        assert!(!a.s().doc.has_selection);
        a.tool(Tool::EllipseMarquee);
        a.drag(&[[100.0, 100.0], [300.0, 260.0]]);
        assert_eq!(a.s().doc.selection.get(200, 180), 255);
        a.tool(Tool::Lasso);
        a.drag(&[[400.0, 100.0], [600.0, 120.0], [560.0, 300.0], [420.0, 280.0]]);
        assert_eq!(a.s().doc.selection.get(500, 200), 255);
        for tool in [Tool::MagicWand, Tool::QuickSelect] {
            a.run("select.deselect", json!({}));
            a.tool(tool);
            a.drag(&[[560.0, 200.0], [580.0, 220.0], [600.0, 240.0]]);
            assert!(a.s().doc.has_selection, "{tool:?}: {:?}", a.messages());
        }
        a.menu("Select", "view.toggleQuickMask");
        assert!(a.st().quick_mask);
        a.st().set_tool(Tool::Brush);
        a.drag(&[[100.0, 400.0], [200.0, 400.0]]);
        a.menu("Select", "view.toggleQuickMask");
        assert!(!a.st().quick_mask);
        // The object tool finds the disc of the small document.
        a.st().add_doc(small_document());
        a.frame();
        a.tool(Tool::ObjectSelect);
        a.drag(&[[14.0, 3.0], [48.0, 30.0], [82.0, 61.0]]);
        assert!(a.s().doc.has_selection, "{:?}", a.messages());
        let at = |x, y| a.s().doc.selection.get(x, y);
        assert!(at(48, 32) > 200 && at(17, 6) < 60, "{} {}", at(48, 32), at(17, 6));
    }),
    ("fill, gradient, sample and measure", |a| {
        a.menu("Layer", "layer.new.layer");
        a.st().session_mut().foreground = Rgba8::new(10, 200, 30, 255);
        a.tool(Tool::Bucket);
        a.press([400.0, 300.0]);
        assert_eq!(a.layer().pixels.get_pixel(400, 300), Rgba8::new(10, 200, 30, 255));
        a.tool(Tool::Gradient);
        let before = a.picture();
        a.drag(&[[100.0, 100.0], [700.0, 400.0]]);
        assert_ne!(a.picture(), before);
        a.tool(Tool::Eyedropper);
        a.press([150.0, 120.0]);
        a.tool(Tool::Ruler);
        a.drag(&[[100.0, 100.0], [400.0, 300.0]]);
        assert!(a.st().tools.sample.line.is_some());
        a.tool(Tool::Count);
        a.press([200.0, 200.0]);
        a.press([260.0, 200.0]);
    }),
    ("vector tools and type", |a| {
        for tool in [Tool::Rectangle, Tool::Ellipse, Tool::Triangle, Tool::Polygon, Tool::Star, Tool::Line] {
            let n = a.s().doc.layers.len();
            a.tool(tool);
            a.drag(&[[200.0, 150.0], [300.0, 200.0], [420.0, 300.0]]);
            assert_eq!(a.s().doc.layers.len(), n + 1, "{tool:?}");
            assert_eq!(a.layer().kind, LayerKind::Shape, "{tool:?}");
        }
        // A line goes from the start of the drag to its end, in each direction.
        a.st().session_mut().foreground = Rgba8::new(250, 10, 200, 255);
        for (from, to) in
            [([200.0, 300.0], [420.0, 150.0]), ([420.0, 300.0], [200.0, 150.0]), ([200.0, 220.0], [420.0, 220.0]), ([300.0, 150.0], [300.0, 300.0])]
        {
            a.tool(Tool::Line);
            a.drag(&[from, [310.0, 225.0], to]);
            let picture = a.s().composite_output();
            for p in [from, to] {
                let near = |x: f32| [x as u32 - 3, x as u32 - 1, x as u32, x as u32 + 2];
                let found = near(p[0]).iter().any(|x| near(p[1]).iter().any(|y| picture.get_pixel(*x, *y) == Rgba8::new(250, 10, 200, 255)));
                assert!(found, "the line from {from:?} to {to:?} has no end at {p:?}");
            }
        }
        a.tool(Tool::Pen);
        for p in [[100.0, 100.0], [220.0, 100.0], [160.0, 220.0], [100.0, 100.0]] {
            a.press(p);
        }
        assert!(!a.s().paths.is_empty());
        a.escape();
        a.tool(Tool::Type);
        let n = a.s().doc.layers.len();
        a.press([300.0, 400.0]);
        a.type_text("Hello Rattle");
        a.chord(Key::Escape, NONE);
        assert_eq!(a.s().doc.layers.len(), n + 1);
        assert_eq!(a.layer().kind, LayerKind::Text);
        let id = a.layer().id;
        assert!(a.s().type_specs[&id].text.contains("Hello Rattle"));
    }),
    ("adjustment layers and fill layers", |a| {
        for id in ["layer.newAdjustmentLayer.curves", "layer.newAdjustmentLayer.levels", "layer.newAdjustmentLayer.hueSaturation"] {
            let (n, before) = (a.s().doc.layers.len(), a.steps());
            a.menu("Layer", id);
            if a.dialog() {
                a.ok();
            }
            assert_eq!(a.s().doc.layers.len(), n + 1, "{id}");
            assert_eq!(a.layer().kind, LayerKind::Adjustment, "{id}");
            assert_eq!(a.steps(), before + 1, "{id}");
        }
        a.menu("Layer", "layer.newFillLayer.gradient");
        if a.dialog() {
            a.ok();
        }
        assert_eq!(a.layer().kind, LayerKind::Fill);
    }),
    ("a filter preview does not change the document", |a| {
        a.st().select_layer(0);
        let (n, before) = (a.steps(), a.picture());
        a.menu("Filter", "filter.blur.gaussianBlur");
        assert!(a.dialog());
        a.escape();
        assert!(!a.dialog());
        assert_eq!(a.steps(), n);
        assert_eq!(a.picture(), before);
        a.menu("Filter", "filter.blur.gaussianBlur");
        a.ok();
        assert_eq!(a.steps(), n + 1);
        assert_ne!(a.picture(), before);
    }),
    ("image size, canvas size and crop", |a| {
        a.menu("Image", "image.imageSize");
        assert!(a.dialog());
        a.escape();
        a.run("image.imageSize", json!({"width": 480, "height": 300, "w": 480, "h": 300}));
        assert_eq!((a.s().doc.w, a.s().doc.h), (480, 300));
        a.menu("Image", "image.canvasSize");
        assert!(a.dialog());
        a.escape();
        a.tool(Tool::Crop);
        a.drag(&[[40.0, 40.0], [120.0, 100.0], [280.0, 200.0]]);
        a.chord(Key::Enter, NONE);
        assert!(a.s().doc.w < 480, "{}", a.s().doc.w);
    }),
    ("export, save and open", |a| {
        let picture = a.picture();
        for ext in ["rcraft", "psd", "png", "jpg", "tiff", "webp", "bmp", "pdf"] {
            let p = a.path(&format!("picture.{ext}"));
            a.st().session_mut().save_path(&p, &json!({})).unwrap_or_else(|e| panic!("{ext}: {e}"));
            assert!(std::fs::metadata(&p).unwrap().len() > 100, "{ext}");
        }
        for ext in ["rcraft", "psd", "png"] {
            let p = a.path(&format!("picture.{ext}"));
            let n = a.st().docs.len();
            assert!(a.st().open_file(&p), "{ext}: {:?}", a.messages());
            assert_eq!(a.st().docs.len(), n + 1);
            a.frame();
            assert_eq!((a.s().doc.w, a.s().doc.h), (960, 600));
            if ext != "psd" {
                assert_eq!(a.picture(), picture, "{ext}");
            }
        }
        assert!(a.s().doc.layers.len() == 1);
        a.click("tab-0");
        assert_eq!(a.st().active, 0);
        a.chord(Key::Command('e'), Mods { alt: true, shift: true, ..CMD });
        a.escape();
        a.click("export");
        assert!(a.dialog());
        a.escape();
    }),
    ("search, menus and appearance", |a| {
        a.chord(Key::Command('k'), CMD);
        assert!(a.dialog());
        a.type_text("invert");
        a.escape();
        a.click("menu-Layer");
        assert!(a.st().menu.is_open());
        a.escape();
        assert!(!a.st().menu.is_open());
        for p in [Palette::Light, Palette::Gray, Palette::Medium, Palette::Dark] {
            a.st().palette = p;
            a.frame();
        }
        let r = a.st().view.rulers;
        a.chord(Key::Command('r'), CMD);
        assert_ne!(a.st().view.rulers, r);
        a.menu("View", "view.toggleCompare");
        assert!(a.st().view.compare.is_some());
        a.menu("View", "view.toggleCompare");
        assert!(a.st().view.compare.is_none());
        a.menu("Help", "help.shortcuts");
        assert!(a.dialog());
        a.escape();
    }),
    ("history", |a| {
        for _ in 0..4 {
            a.menu("Layer", "layer.new.layer");
        }
        let (n, len) = (a.steps(), a.s().doc.layers.len());
        a.chord(Key::Command('z'), CMD);
        a.chord(Key::Command('z'), CMD);
        assert_eq!((a.steps(), a.s().future.len(), a.s().doc.layers.len()), (n - 2, 2, len - 2));
        a.st().session_mut().jump_to_history(n);
        a.st().touch();
        a.frame();
        assert_eq!((a.steps(), a.s().doc.layers.len()), (n, len));
    }),
    ("smart objects, actions and variables", |a| {
        a.st().select_layer(0);
        a.menu("Layer", "layer.smartObjects.convertToSmartObject");
        let id = a.layer().id;
        assert!(a.s().smart_objects.contains_key(&id) || a.layer().kind != LayerKind::Raster, "{:?}", a.messages());
        let before = a.picture();
        a.engine("filter.blur.gaussianBlur", json!({"radius": 4}));
        assert_ne!(a.picture(), before);
        a.engine("actions.newSet", json!({"name": "Test"}));
        assert!(a.s().v5.automate.library.sets.iter().any(|s| s.name == "Test"));
    }),
    ("motion, scene, print and shaders", |a| {
        a.st().timeline_open = true;
        a.frame();
        for p in [Panel::Scene, Panel::Ai, Panel::Plugins, Panel::Data] {
            a.st().panel = Some(p);
            a.frame();
        }
        a.menu("File", "file.print");
        assert!(a.dialog());
        a.escape();
        a.run("filter.shaderLab", json!({}));
        a.escape();
    }),
    ("the pen changes the stroke and its end erases", |a| {
        a.menu("Layer", "layer.new.layer");
        a.tool(Tool::Brush);
        a.st().tools.paint.pressure_size = true;
        let stroke = |a: &mut App, pressure: f32, eraser: bool| {
            let mut pen = PointerMetrics::default();
            pen.pressure = Some(pressure);
            pen.eraser = eraser;
            a.pen = Some(pen);
            a.drag(&[[200.0, 150.0], [300.0, 150.0], [420.0, 150.0]]);
            a.pen = None;
            a.layer().pixels.data.chunks(4).filter(|p| p[3] > 127).count()
        };
        let light = stroke(a, 0.3, false);
        a.chord(Key::Command('z'), CMD);
        let strong = stroke(a, 1.0, false);
        assert!(light * 3 < strong * 2, "{light} pixels with little pressure, {strong} with full pressure");
        let rest = stroke(a, 1.0, true);
        assert!(rest * 2 < strong, "the eraser end leaves {rest} of {strong} pixels");
    }),
    ("the mouse makes a line with the same width everywhere", |a| {
        a.menu("Layer", "layer.new.layer");
        a.tool(Tool::Brush);
        a.st().tools.paint.smoothing = 0.0;
        // The number of painted pixels in a column. The mouse moves faster and faster.
        let width = |a: &App, x: u32| {
            let l = a.layer();
            let column = x as i32 - l.offset_x;
            let painted = |y: &u32| l.pixels.data[((y * l.pixels.w) as usize + column as usize) * 4 + 3] > 127;
            (0..l.pixels.h).filter(painted).count()
        };
        let line = [[200.0, 200.0], [204.0, 200.0], [212.0, 200.0], [230.0, 200.0], [270.0, 200.0], [340.0, 200.0], [440.0, 200.0]];
        a.drag(&line);
        let same = [215, 300, 400].map(|x| width(a, x));
        assert!(same[0] >= 20 && same.iter().all(|w| w.abs_diff(same[0]) <= 1), "{same:?}");
        a.chord(Key::Command('z'), CMD);
        a.st().tools.paint.speed_pressure = true;
        a.drag(&line);
        assert!(width(a, 400) + 4 < width(a, 206), "{} {}", width(a, 400), width(a, 206));
    }),
    ("the wheel scrolls a list and zooms the picture", |a| {
        let send = |a: &mut App, ev: WheelEvent| {
            a.rt.wheel_event(ev);
            a.frame();
        };
        // The sample has more layers than the panel shows.
        let row = format!("ly-row-{}", a.s().doc.layers.last().expect("the top layer").id);
        let place = |a: &App| a.rt.find(&row).map_or(f32::MIN, |p| p.1);
        let before = place(a);
        let (x, y) = a.rt.find("ly-list").expect("the list of the layers");
        a.rt.pointer_move(x, y);
        a.frame();
        // A turn toward the person shows what is below.
        (0..3).for_each(|_| send(a, WheelEvent::new(0.0, -40.0).at(x, y)));
        // A pause ends a turn. Until then, all its steps go to the same area.
        (0..60).for_each(|_| a.frame());
        assert!(place(a) < before - 30.0, "the first row stays at {before}: {}", place(a));
        let r = shell::stage_rect(&a.rt.state);
        let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let view = |a: &App| (a.rt.state.doc_view().zoom, a.rt.state.doc_view().center);
        a.rt.pointer_move(x, y);
        a.frame();
        let start = view(a);
        send(a, WheelEvent::new(0.0, 120.0).at(x, y));
        assert!(view(a).0 > start.0, "a turn away from the person makes the picture larger");
        // Two fingers on a touchpad move the view, and a pinch zooms.
        (0..60).for_each(|_| a.frame());
        let before = view(a);
        send(a, WheelEvent::new(-30.0, -20.0).at(x, y).precise(true));
        let after = view(a);
        assert!(after.0 == before.0 && after.1[0] > before.1[0] && after.1[1] > before.1[1], "{before:?} {after:?}");
        a.rt.magnify_event(MagnifyEvent::new(0.5).at(x, y));
        a.frame();
        assert!((view(a).0 / after.0 - 1.5).abs() < 0.01, "a pinch zooms: {after:?} {:?}", view(a));
    }),
    ("a message does not cover an open menu", |a| {
        a.st().error("This layer has no pixels to paint on. Add a new layer, or rasterize this one.");
        a.frame();
        let (x, y) = a.rt.find("toast-0").expect("the window shows the message");
        a.click("menu-Filter");
        let menu = a.rt.find("menu-Filter").unwrap().0;
        // The menu is at the left part of the message.
        a.rt.pointer_move(menu + 60.0, y);
        a.rt.pointer_down(menu + 60.0, y);
        a.rt.pointer_up(menu + 60.0, y);
        a.frame();
        assert!(a.st().menu.is_open() && a.st().toasts.len() == 1, "the press goes to the menu");
        a.escape();
        a.rt.pointer_move(x, y);
        a.rt.pointer_down(x, y);
        a.rt.pointer_up(x, y);
        a.frame();
        assert!(a.st().toasts.is_empty(), "a press on the message removes it");
    }),
    ("the timeline plays with the clock of the window", |a| {
        timeline::sample(a.st());
        a.frame();
        a.click("tl-first");
        a.click("tl-play");
        assert!(timeline::is_playing(a.st()));
        let mut seen = HashSet::new();
        for i in 0..30 {
            a.rt.update(|s, tx| {
                s.poll(i as f64 / 30.0, tx);
            });
            a.frame();
            if let Timeline::Video(v) = &a.s().v5.motion.timeline {
                seen.insert(v.current);
            }
        }
        assert!(seen.len() >= 20, "{} moments in one second", seen.len());
        a.click("tl-play");
        assert!(!timeline::is_playing(a.st()));
    }),
    ("the arrow keys and Delete work", |a| {
        let i = a.s().doc.layers.iter().rposition(|l| l.kind == LayerKind::Raster && !l.flags.locked_all).expect("a pixel layer");
        a.st().select_layer(i);
        a.tool(Tool::Move);
        let x = a.layer().offset_x;
        a.chord(Key::Right, NONE);
        a.chord(Key::Right, Mods { shift: true, ..NONE });
        assert_eq!(a.layer().offset_x, x + 11);
        a.tool(Tool::RectMarquee);
        // The middle of the content of the layer.
        let b = crate::layers::bounds(&a.s().doc, a.layer().id).expect("the layer has content");
        a.drag(&[[b.x + b.w * 0.25, b.y + b.h * 0.25], [b.x + b.w * 0.75, b.y + b.h * 0.75]]);
        let before = a.layer().pixels.data.clone();
        a.chord(Key::Delete, NONE);
        assert_ne!(a.layer().pixels.data, before, "Delete removes the selected pixels");
    }),
    ("the list of a tool group does not cover the rail", |a| {
        assert_eq!(a.st().tools.tool, Tool::Move);
        a.click("tool-Move");
        assert!(a.st().controls.open_select.is_some() && a.has("tool-flyout"));
        a.click("tool-Brush");
        assert_eq!(a.st().tools.tool, Tool::Brush);
        assert!(a.st().controls.open_select.is_none());
        a.click("tool-Brush");
        assert!(a.st().controls.open_select.is_some());
        // A press on the stage only closes the list.
        let steps = a.steps();
        a.press([400.0, 300.0]);
        assert!(a.st().controls.open_select.is_none() && a.steps() == steps);
    }),
    ("pictures and files come from other programs", |a| {
        a.st().system_clipboard = true;
        a.tool(Tool::RectMarquee);
        a.drag(&[[200.0, 150.0], [400.0, 300.0]]);
        // Copy Merged, because the active layer can be empty here.
        a.chord(Key::Command('c'), Mods { shift: true, ..CMD });
        let own = a.clipboard.content().and_then(|c| c.image().cloned()).expect("the system gets the copy");
        assert!(own.png().starts_with(b"\x89PNG"));
        let at = a.s().clipboard.as_ref().map(|c| (c.x, c.y));
        // Another program writes a red picture. Paste must use it.
        let mut red = Surface::blank(32, 20);
        red.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[230, 20, 20, 255]));
        let png = Clipboard::from_surface(&red).unwrap().to_png().unwrap();
        a.clipboard.set_content(ClipboardContent::default().with_image(ClipboardImage::from_png(png).unwrap()));
        let layers = a.s().doc.layers.len();
        a.chord(Key::Command('v'), CMD);
        assert_eq!(a.s().doc.layers.len(), layers + 1, "{:?}", a.messages());
        let c = a.s().clipboard.as_ref().unwrap();
        assert_eq!(((c.pixels.w, c.pixels.h), c.document), ((32, 20), (0, 0)));
        assert_ne!(Some((c.x, c.y)), at);
        // A picture on the canvas becomes a layer. A picture on the tabs opens in a new tab.
        let file = a.path("dropped.png");
        std::fs::write(&file, own.png()).unwrap();
        let (tabs, layers, r) = (a.rt.state.docs.len(), a.s().doc.layers.len(), shell::stage_rect(&a.rt.state));
        a.rt.drop_files(vec![file.clone()], Some((r.x + r.w * 0.5, r.y + r.h * 0.5)));
        a.frame();
        assert_eq!((a.rt.state.docs.len(), a.s().doc.layers.len()), (tabs, layers + 1), "{:?}", a.messages());
        a.rt.drop_files(vec![file], Some((300.0, 4.0)));
        a.frame();
        assert_eq!(a.rt.state.docs.len(), tabs + 1, "{:?}", a.messages());
    }),
];

/// Runs the same action in a new window and collects the problems.
fn check(problems: &mut Vec<String>, name: &str, f: impl FnOnce()) {
    if let Err(e) = catch_unwind(AssertUnwindSafe(f)) {
        let text = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
        problems.push(format!("{name}: {text}"));
    }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rattlecraft-e2e-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the folder for the test files");
    dir
}

fn report(problems: Vec<String>, name: &str) {
    let _ = std::fs::remove_dir_all(folder(name));
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn a_person_uses_the_complete_window() {
    let dir = folder("steps");
    let mut problems = Vec::new();
    for (name, step) in STEPS {
        check(&mut problems, name, || step(&mut App::new(&dir)));
    }
    report(problems, "steps");
}

/// Commands that need a person, another program or a device.
fn needs_a_person(id: &str) -> bool {
    id.starts_with("file.scripts") || matches!(id, "file.submitPrintJob" | "file.printOneCopy" | "ui.quit")
}

#[test]
fn each_command_works_or_gives_a_reason() {
    let dir = folder("commands");
    let mut problems = Vec::new();
    let mut dialogs = 0;
    for c in commands::all().filter(|c| !needs_a_person(c.id)) {
        check(&mut problems, c.id, || {
            let mut a = App::small(&dir);
            // Some dialogs show their preview at once, so the picture comes from before the command.
            let before = a.picture();
            a.run(c.id, json!({}));
            if a.dialog() {
                dialogs += 1;
                a.escape();
                assert!(!a.dialog(), "Escape does not close the dialog");
                assert_eq!(a.picture(), before, "a dialog that is cancelled changes the picture");
                a.run(c.id, json!({}));
                a.rt.update(|s, _| {
                    s.confirm_dialog();
                });
                a.frame();
                a.rt.update(|s, _| {
                    s.cancel_dialog();
                });
            }
            a.frame();
            assert!(!a.st().gesture_active(), "an edit stays open");
        });
    }
    println!("{dialogs} commands open a dialog");
    report(problems, "commands");
}

#[test]
fn undo_brings_back_the_picture_after_each_command() {
    let dir = folder("undo");
    let mut problems = Vec::new();
    for c in commands::all().filter(|c| {
        !needs_a_person(c.id)
            && !c.id.starts_with("edit.undo")
            && !c.id.starts_with("edit.redo")
            && !c.id.starts_with("history.")
            && !c.id.starts_with("view.")
            && !c.id.starts_with("ui.")
            && !c.id.starts_with("file.")
            // The eye of a channel changes only the view.
            && c.id != "channels.toggleVisibility"
    }) {
        check(&mut problems, c.id, || {
            let mut a = App::small(&dir);
            let (before, layers) = (a.picture(), a.s().doc.layers.len());
            let n = a.steps();
            if a.st().session_mut().dispatch(c.id, &json!({})).is_err() {
                return;
            }
            let steps = a.steps();
            assert!(steps <= n + 1, "{} undo steps", steps - n);
            if steps == n {
                assert_eq!(a.picture(), before, "the picture changes without an undo step");
                return;
            }
            a.st().session_mut().undo();
            assert_eq!(a.s().doc.layers.len(), layers, "undo does not bring back the layers");
            assert_eq!(a.picture(), before, "undo does not bring back the picture");
        });
    }
    report(problems, "undo");
}

#[test]
fn each_scene_and_each_tool_draws_in_each_window_size() {
    let mut problems = Vec::new();
    for (name, set) in scenes::all() {
        check(&mut problems, name, || {
            for size in [(1080.0, 680.0), (1440.0, 900.0), (2200.0, 1300.0)] {
                let mut s = AppState::new(true);
                s.win.set([size.0, size.1]);
                set(&mut s);
                let mut rt = Runtime::new(s, shell::view, size, Env { system_dark: true, scale: 1.0 });
                rt.frame(0.0);
                assert!(rt.find("root").is_some());
            }
        });
    }
    for tool in GROUPS.iter().flat_map(|(_, t)| t.iter().copied()) {
        check(&mut problems, tool.name(), || {
            let mut a = App::new(&std::env::temp_dir());
            a.st().set_tool(tool);
            a.frame();
            a.st().select_layer(0);
            a.drag(&[[300.0, 200.0], [340.0, 230.0], [400.0, 260.0]]);
            a.escape();
            a.escape();
            assert!(!a.st().gesture_active(), "an edit stays open");
        });
    }
    for lower in [Lower::Layers, Lower::Channels, Lower::Paths] {
        check(&mut problems, lower.name(), || {
            let mut a = App::new(&std::env::temp_dir());
            a.click(&format!("lower-{}", lower.name()));
            assert_eq!(a.st().lower, lower);
        });
    }
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}
