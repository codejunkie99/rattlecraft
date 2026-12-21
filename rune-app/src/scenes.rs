//! Named states of the window for screenshots and tests.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

use crate::app::AppState;
use crate::panels::{Lower, Panel};
use crate::tools::Tool;
use crate::ui::tokens::Palette;

pub type Scene = (&'static str, fn(&mut AppState));

const BASE: &[Scene] = &[
    ("default", |_| {}),
    ("home", |s| {
        s.home = true;
        s.recent = ["/home/person/Pictures/coast at dusk.rcraft", "/home/person/Pictures/poster.psd", "/home/person/Downloads/portrait.png"].map(Into::into).to_vec();
    }),
    ("brush", |s| s.set_tool(Tool::Brush)),
    ("light", |s| {
        s.palette = Palette::Light;
        s.set_tool(Tool::Brush);
    }),
    ("medium", |s| s.palette = Palette::Medium),
    ("gray", |s| s.palette = Palette::Gray),
    ("menu", |s| s.menu.open("Image", &[2])),
    ("menu_layer", |s| s.menu.open("Layer", &[0])),
    ("menu_window", |s| s.menu.open("Window", &[])),
    ("flyout", |s| s.controls.open_select = Some(format!("tools-{}", Tool::Rectangle.group().index()))),
    ("selection", |s| {
        s.cmd("select.all");
        s.apply("select.modify.contract", &json!({"radius": 90}));
    }),
    ("rulers", |s| {
        s.view.rulers = true;
        s.apply("view.addGuideH", &json!({"pos": 200}));
        s.apply("view.addGuideV", &json!({"pos": 320}));
        s.hover = Some([300.0, 260.0]);
    }),
    ("zoomed", |s| {
        s.view.rulers = true;
        s.change_view(|v, stage, _| v.zoom_at(12.0, [stage[0] * 0.4, stage[1] * 0.3], stage));
    }),
    ("rotated", |s| s.change_view(|v, _, _| v.angle = 12.0)),
    ("compare", |s| {
        s.select_layer(0);
        s.apply("image.adjustments.desaturate", &json!({}));
        s.view.compare = Some(0.5);
    }),
    ("clean", |s| s.view.clean = true),
    ("timeline", |s| s.timeline_open = true),
    ("layers_only", |s| s.panel = None),
    ("tabs", |s| {
        s.add_doc(StudioSession::new_blank("Untitled 2", 800, 600, Rgba8::white()));
        s.docs[1].session.dirty = true;
        s.activate(0);
    }),
    ("toast", |s| {
        s.info("Saved /home/person/Pictures/coast at dusk.rcraft");
        s.error("Cannot open portrait.xcf. The format is not supported.");
    }),
    ("channels", |s| s.show_lower(Lower::Channels)),
    ("paths", |s| s.show_lower(Lower::Paths)),
    ("painting", |s| {
        s.panel = Some(Panel::Brushes);
        s.set_tool(Tool::Brush);
        s.hover = Some([400.0, 300.0]);
    }),
];

/// All scenes: the ones above, and the ones of the panels and dialogs.
pub fn all() -> &'static [Scene] {
    let mut v = BASE.to_vec();
    for list in crate::panels::scenes().into_iter().chain(crate::dialogs::scenes()) {
        v.extend(list);
    }
    v.extend(crate::tools::scenes());
    v.leak()
}

/// Sends a key to the application, for scenes and tests.
pub fn press(s: &mut AppState, key: Key, mods: Mods) -> bool {
    crate::keymap::on_key(s, &KeyEvent { key, mods }, &mut rune::Tx::default())
}
