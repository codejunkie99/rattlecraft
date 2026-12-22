//! Panels of the dock. A new panel is a new file and one line in the table below.
//!
//! Each panel module has:
//! - `State`: what the panel remembers, for example a filter text. It implements `Default`.
//! - `view(ui) -> El`: the content below the panel header. The width is [`W`].
//! - `header(ui) -> Option<El>`: buttons at the right end of the header.

use rune::{El, Icon};

use crate::ui::Ui;
use crate::ui::icons;
use crate::ui::tokens::size;

/// The width of the content of a panel without its padding.
pub const W: f32 = size::DOCK_W - 1.0 - 2.0 * size::PAD;

macro_rules! panels {
    (upper { $($id:ident $module:ident $name:literal $icon:ident $bottom:literal),+ $(,)? } lower { $($low:ident $low_module:ident $low_name:literal),+ $(,)? }) => {
        $(pub mod $module;)+
        $(pub mod $low_module;)+

        /// The panels in the upper part of the dock, and the timeline below the stage.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Panel { $($id),+ }

        /// The panels in the lower part of the dock.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub enum Lower { #[default] $($low),+ }

        #[derive(Default)]
        pub struct PanelStates {
            $(pub $module: $module::State,)+
            $(pub $low_module: $low_module::State,)+
        }

        impl Panel {
            pub const ALL: &[Panel] = &[$(Panel::$id),+];

            pub fn name(self) -> &'static str {
                match self { $(Panel::$id => $name),+ }
            }

            pub fn icon(self) -> &'static Icon {
                match self { $(Panel::$id => &icons::$icon),+ }
            }

            /// True for the group of buttons at the lower end of the rail.
            pub fn at_bottom(self) -> bool {
                match self { $(Panel::$id => $bottom),+ }
            }

            pub fn view(self, ui: &Ui) -> El {
                match self { $(Panel::$id => $module::view(ui)),+ }
            }

            pub fn header(self, ui: &Ui) -> Option<El> {
                match self { $(Panel::$id => $module::header(ui)),+ }
            }
        }

        impl Lower {
            pub const ALL: &[Lower] = &[$(Lower::$low),+];

            pub fn name(self) -> &'static str {
                match self { $(Lower::$low => $low_name),+ }
            }

            pub fn view(self, ui: &Ui) -> El {
                match self { $(Lower::$low => $low_module::view(ui)),+ }
            }

            pub fn header(self, ui: &Ui) -> Option<El> {
                match self { $(Lower::$low => $low_module::header(ui)),+ }
            }
        }
    };
}

panels! {
    upper {
        Properties properties "Properties" PROPERTIES false,
        Adjustments adjustments "Adjustments" ADJUSTMENTS false,
        Styles styles "Styles" STYLES false,
        Color color "Color" COLOR false,
        Library library "Libraries" SWATCHES false,
        Brushes brushes "Brushes" BRUSHES false,
        Character character "Character" CHARACTER false,
        History history "History" HISTORY false,
        Actions actions "Actions" ACTIONS false,
        Info info "Navigator" NAVIGATOR false,
        Timeline timeline "Timeline" TIMELINE true,
        Scene scene "3D" CUBE true,
        Ai ai "AI" AI true,
        Plugins plugins "Plug-ins" PLUGIN true,
        Data data "Variables" DATA true,
    }
    lower {
        Layers layers "Layers",
        Channels channels "Channels",
        Paths paths "Paths",
    }
}

/// The scenes of the panels. Each module that has scenes adds a line.
pub fn scenes() -> Vec<Vec<crate::scenes::Scene>> {
    vec![
        properties::scenes(),
        adjustments::scenes(),
        styles::scenes(),
        info::scenes(),
        layers::scenes(),
        channels::scenes(),
        paths::scenes(),
        history::scenes(),
        color::scenes(),
        library::scenes(),
        brushes::scenes(),
        character::scenes(),
        scene::scenes(),
        ai::scenes(),
        plugins::scenes(),
        actions::scenes(),
        data::scenes(),
        timeline::scenes(),
    ]
}
