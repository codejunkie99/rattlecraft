//! Filters with a common registry, a runner, previews and smart filters.
//!
//! [`all`] lists the filters, [`run`] applies one to the active layer, and [`preview`]
//! computes a part of the canvas for a dialog. See `docs/studio5/filters.md`.

use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};

use super::deep::DeepBuffer;
use super::{Area, AreaState};
use crate::rt_core::doc::Document;
use crate::session::{COMMAND_CATALOG, CommandSpec, StudioSession};
use registry::{FilterSpec, ParamSpec};

pub mod core;
pub mod gallery;
pub mod quick;
pub mod registry;
pub mod runner;

pub use runner::{Control, Image, Job, Output, Target, fade, preview, preview_with, run, run_with};

/// The filter that the command `filter.last` repeats.
#[derive(Clone, Debug)]
pub struct LastFilter {
    pub id: &'static str,
    /// The parameters of the caller, with the target and the other options of the runner.
    pub params: Value,
}

/// The data to mix the result of the last filter with the pixels from before.
#[derive(Clone)]
pub struct Fade {
    /// The name of the filter, for the menu text "Fade Gaussian Blur…".
    pub label: &'static str,
    /// The id of the layer that was active.
    pub layer: u32,
    pub target: Target,
    pub before: Arc<Image>,
    pub before_deep: Option<DeepBuffer>,
    /// The changed document area: x, y, width, height.
    pub area: [i64; 4],
    /// The weight of the filter for each pixel of `area`: selection times filter mask.
    /// `None` means full weight.
    pub weight: Option<Arc<Vec<u8>>>,
    /// A number for the pixels after the filter. The fade is possible only while they stay.
    pub after: u64,
}

#[derive(Clone, Default)]
pub struct State {
    /// An application setting: it stays after an undo step and for a new document.
    pub last: Option<LastFilter>,
    /// Valid until the next change. [`fade`] checks this.
    pub fade: Option<Fade>,
}

impl State {
    /// The name of the last filter for the menu, for example "Gaussian Blur".
    pub fn last_label(&self) -> Option<&'static str> {
        find(self.last.as_ref()?.id).map(|f| f.name())
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.fade = None;
    }

    fn restore_from(&mut self, _snapshot: &Self) {
        self.fade = None;
    }
}

pub struct Module;

const LAST: CommandSpec = CommandSpec {
    id: "filter.last",
    label: "Last Filter",
    menu: "Filter",
    shortcut: Some("Ctrl+Cmd+F"),
    description: "Use the last filter again with the same values",
};

/// All filters, in menu order.
pub fn all() -> impl Iterator<Item = &'static FilterSpec> {
    core::FILTERS.iter().chain(gallery::FILTERS)
}

pub fn find(id: &str) -> Option<&'static FilterSpec> {
    all().find(|f| f.id == id)
}

fn in_base_catalog(id: &str) -> bool {
    COMMAND_CATALOG.iter().any(|c| c.id == id)
}

impl Area for Module {
    fn name(&self) -> &'static str {
        "filters"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        static NEW: LazyLock<Vec<CommandSpec>> = LazyLock::new(|| {
            let new = all().filter(|f| !in_base_catalog(f.id));
            let new = new.map(|f| CommandSpec { id: f.id, label: f.label, menu: "Filter", shortcut: None, description: f.description });
            [LAST, gallery::stack::COMMAND].into_iter().chain(new).collect()
        });
        &NEW
    }

    fn overrides(&self) -> &'static [&'static str] {
        static OLD: LazyLock<Vec<&'static str>> = LazyLock::new(|| all().map(|f| f.id).filter(|id| in_base_catalog(id)).collect());
        &OLD
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        find(id).map_or(&[], |f| f.params)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        if id == LAST.id {
            let last = session.v5.filters.last.clone().ok_or("No filter was used yet")?;
            let spec = find(last.id).ok_or("No filter was used yet")?;
            return run(session, spec, &last.params);
        }
        if id == gallery::stack::COMMAND.id {
            // Without a list of filters, the command opens the window.
            if params.get("entries").is_none_or(Value::is_null) {
                return Ok(json!({"ui_action": "filterGallery"}));
            }
            return match super::smart::apply_as_smart_filter(session, id, params) {
                Some(result) => result,
                None => gallery::stack::run_command(session, params),
            };
        }
        match find(id) {
            Some(spec) => run(session, spec, params),
            None => Err(format!("Unknown command: {id}")),
        }
    }
}

#[cfg(test)]
mod tests;
