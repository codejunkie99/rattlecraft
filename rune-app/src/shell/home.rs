//! The start screen.

use rune::El;

use crate::geometry::Rect;
use crate::ui::Ui;

pub fn view(ui: &Ui, area: Rect) -> El {
    let _ = area;
    ui.empty("Start", "", None)
}
