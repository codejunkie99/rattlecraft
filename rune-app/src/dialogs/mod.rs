//! Dialogs and workspaces.
//!
//! A dialog is a type that implements [`Dialog`]. The application has at most one open dialog. The shell draws the frame
//! with title, Cancel and the main button. The dialog draws only its content.
//!
//! A new dialog is a new file and one line in [`open_for`] or [`open_action`].

use std::any::Any;

use rune::{El, KeyEvent, Shape};

use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::panels::Panel;
use crate::tools::{StageInput, Tool};
use crate::ui::{Bar, Ui};

pub mod about;
pub mod batch;
pub mod blur_gallery;
pub mod camera_raw;
pub mod close;
pub mod color_picker;
pub mod color_range;
pub mod colorize;
pub mod command;
pub mod comps;
pub mod content_fill;
pub mod export;
pub mod filter_gallery;
pub mod layer_style;
pub mod liquify;
pub mod new_document;
pub mod palette;
pub mod path;
pub mod preferences;
pub mod print;
pub mod recovery;
pub mod select_mask;
pub mod shader;
pub mod shortcuts;
pub mod sizes;
pub mod transform;
pub mod video;
pub mod warp;
pub mod workspace;

/// Where the shell puts a dialog. The sizes are the sizes of the content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// In the middle of the window, in front of a dim layer. The person cannot use the stage.
    Modal { w: f32, h: f32 },
    /// At the right side of the stage. The picture stays visible, and the zoom and hand tools work.
    Inspector { w: f32, h: f32 },
    /// Instead of the dock, with the complete height. For work that needs many controls, for example Select and Mask.
    Workspace { w: f32 },
    /// In the options bar. For work directly on the picture, for example Free Transform.
    Bar,
    /// Like `Modal`, but without title and buttons.
    Plain { w: f32, h: f32 },
}

pub trait Dialog: Any {
    fn title(&self, st: &AppState) -> String;

    fn place(&self, st: &AppState) -> Place;

    /// The content. The shell gives it the size of [`Dialog::place`].
    fn view(&self, ui: &Ui) -> El;

    /// The controls of a dialog with [`Place::Bar`].
    fn bar(&self, _ui: &Ui, bar: Bar) -> El {
        bar.finish()
    }

    /// The main button and the Enter key. The result `false` keeps the dialog open.
    fn confirm(&mut self, st: &mut AppState) -> bool;

    /// The Cancel button, the Escape key and a change of the document. The shell removes the preview itself.
    fn cancel(&mut self, _st: &mut AppState) {}

    fn confirm_label(&self) -> &str {
        "OK"
    }

    /// True if [`Dialog::confirm`] reads the open text field itself. For other dialogs, the text goes to its control first, as
    /// with the Enter key.
    fn takes_text(&self) -> bool {
        false
    }

    /// False dims the main button.
    fn can_confirm(&self, _st: &AppState) -> bool {
        true
    }

    /// Controls at the left end of the footer, for example the preview switch.
    fn footer(&self, _ui: &Ui) -> Option<El> {
        None
    }

    /// A drag on the stage. The result `true` means that the dialog used the event.
    fn stage_input(&mut self, _st: &mut AppState, _e: &StageInput) -> bool {
        false
    }

    /// Lines and handles above the picture.
    fn overlay(&self, _ui: &Ui, _xf: &ViewXform, shape: Shape) -> Shape {
        shape
    }

    /// A key that no text field used. Enter and Escape do not come here.
    fn key(&mut self, _st: &mut AppState, _ev: &KeyEvent) -> bool {
        false
    }
}

/// Opens the window of a command. The result is false if the command has none.
pub fn open_for(st: &mut AppState, id: &str) -> bool {
    match id {
        "file.new" => new_document::open(st),
        "file.export.exportAs" => export::open(st),
        "file.print" => print::open(st),
        "image.imageSize" => sizes::open_image_size(st),
        "image.canvasSize" => sizes::open_canvas_size(st),
        "edit.search" => palette::open(st),
        "edit.freeTransform" => transform::open(st),
        "help.shortcuts" => shortcuts::open(st),
        "layer.layerStyle.dialog" => layer_style::open(st),
        "filter.filterGallery" => filter_gallery::open(st),
        "file.automate.batch" => batch::open(st),
        "layer.comps.list" | "layer.comps.apply" => comps::open(st),
        "select.transformSelection" => transform::open_selection(st),
        "ai.colorize" => colorize::open(st),
        _ => return command::open(st, id),
    }
    true
}

/// Opens the window that the engine asks for with `ui_action`. The result is false if there is none.
pub fn open_action(st: &mut AppState, action: &str) -> bool {
    match action {
        "layerStyle" => layer_style::open(st),
        "blendIf" => layer_style::open_blend_if(st),
        "liquify" => liquify::open(st),
        "colorPicker" => color_picker::open(st, color_picker::Target::Foreground),
        "colorRange" => color_range::open(st),
        "contentAwareFill" => content_fill::open(st),
        "selectAndMask" => select_mask::open(st),
        "puppetWarp" => warp::open_puppet(st),
        "perspectiveWarp" => warp::open_perspective(st),
        "warpCage" => warp::open_cage(st),
        "cameraRaw" => camera_raw::open(st),
        "blurGallery" => blur_gallery::open(st),
        "printQueue" => print::open(st),
        "shaderLab" => shader::open(st),
        "shortcuts" => shortcuts::open(st),
        "timeline" => st.timeline_open = true,
        "studio3d" => st.show_panel(Panel::Scene),
        "aiStudio" => st.show_panel(Panel::Ai),
        "colorLab" => st.show_panel(Panel::Color),
        "webSlices" => st.set_tool(Tool::Slice),
        "quickSelect" => st.set_tool(Tool::QuickSelect),
        "gradientMapDialog" => return command::open(st, "image.adjustments.gradientMap"),
        "selectiveColorDialog" => return command::open(st, "image.adjustments.selectiveColor"),
        _ => return false,
    }
    true
}

/// The scenes of the dialogs. Each module that has scenes adds a line.
pub fn scenes() -> Vec<Vec<crate::scenes::Scene>> {
    vec![
        about::scenes(),
        batch::scenes(),
        blur_gallery::scenes(),
        camera_raw::scenes(),
        close::scenes(),
        color_picker::scenes(),
        color_range::scenes(),
        colorize::scenes(),
        command::scenes(),
        comps::scenes(),
        content_fill::scenes(),
        export::scenes(),
        filter_gallery::scenes(),
        layer_style::scenes(),
        liquify::scenes(),
        new_document::scenes(),
        palette::scenes(),
        path::scenes(),
        preferences::scenes(),
        print::scenes(),
        recovery::scenes(),
        select_mask::scenes(),
        shader::scenes(),
        shortcuts::scenes(),
        sizes::scenes(),
        transform::scenes(),
        video::scenes(),
        warp::scenes(),
        crate::shell::home::scenes(),
    ]
}
