//! The Properties panel.

use rune::El;

use crate::ui::Ui;

#[derive(Default)]
pub struct State {}

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    ui.empty("Properties", "This panel is not finished.", None)
}
