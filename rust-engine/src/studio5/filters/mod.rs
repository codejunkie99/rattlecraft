//! Filters with a common registry, previews and smart filters.

use std::sync::LazyLock;

use serde_json::{Value, json};

use super::{Area, AreaState};
use crate::session::{COMMAND_CATALOG, CommandSpec, StudioSession};
use registry::{FilterContext, FilterSpec, ParamSpec, Values};

pub mod core;
pub mod gallery;
pub mod registry;

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

/// All filters, in menu order.
pub fn all() -> impl Iterator<Item = &'static FilterSpec> {
    core::FILTERS.iter().chain(gallery::FILTERS)
}

pub fn find(id: &str) -> Option<&'static FilterSpec> {
    all().find(|f| f.id == id)
}

/// Runs one filter on the active layer with the locks, the selection and one undo step.
pub fn run(session: &mut StudioSession, spec: &'static FilterSpec, params: &Value) -> Result<Value, String> {
    let values = Values::from_json(spec.params, params)?;
    let (foreground, background) = (session.foreground, session.background);
    let seed = params.get("seed").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
    super::edit::edit_active(session, spec.label.trim_end_matches('…'), |s| {
        (spec.run)(s, &values, &FilterContext { foreground, background, seed, map: None })
    })?;
    Ok(json!({"ok": true, "filter": spec.id}))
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
            all()
                .filter(|f| !in_base_catalog(f.id))
                .map(|f| CommandSpec { id: f.id, label: f.label, menu: "Filter", shortcut: None, description: f.description })
                .collect()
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
        match find(id) {
            Some(spec) => run(session, spec, params),
            None => Err(format!("Unknown command: {id}")),
        }
    }
}
