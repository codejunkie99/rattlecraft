//! The Properties panel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rattlecraft_engine::studio5::adjust::auto::Histogram;
use rattlecraft_engine::studio5::adjust::model::LevelsChannel;
use rune::El;
use serde_json::Value;

use crate::ui::Ui;
use crate::widgets::curve::CurveDrag;
use crate::widgets::gradient::StopDrag;

/// What the panel and the shared editors remember. Nothing here belongs to a document.
#[derive(Default)]
pub struct State {
    /// The selected group of controls, for example a color channel, by the prefix of the controls.
    pub groups: HashMap<String, usize>,
    /// The last values of each command with parameters.
    pub last: HashMap<&'static str, Value>,
    /// The selected point of a curve or stop of a gradient.
    pub point: Option<usize>,
    pub curve_drag: Option<CurveDrag>,
    pub stop_drag: Option<StopDrag>,
    /// The handle of the levels editor that a person drags, and the values at the start.
    pub handle: Option<(usize, LevelsChannel)>,
    pub histogram: RefCell<Option<(String, Rc<Histogram>)>>,
}

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    ui.empty("Properties", "This panel is not finished.", None)
}
