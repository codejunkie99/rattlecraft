//! Paths, Boolean operations, shapes, image trace and SVG.

use serde_json::Value;

use super::params::ParamSpec;
use super::{Area, SaveRequest};
use crate::session::{CommandSpec, StudioSession};

pub mod boolean;
mod commands;
mod contact;
pub mod fit;
pub mod geom;
pub mod layer;
pub mod library;
pub mod path;
pub mod pathdata;
pub mod pen;
pub mod shapes;
pub mod simple;
pub mod state;
pub mod stroke;
pub mod svg;
#[cfg(test)]
mod tests;
pub mod trace;

pub use state::{State, add_outline_layer, add_shape_layer, is_shape_layer, refresh, transform_all, transform_layer};

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "vector"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        commands::COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        commands::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, params)
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        svg::open(session, name, bytes)
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        if request.ext != "svg" {
            return None;
        }
        let precision = request.params.get("precision").and_then(Value::as_u64).unwrap_or(3).min(8) as usize;
        let minify = request.params.get("minify").and_then(Value::as_bool).unwrap_or(false);
        Some(svg::export(session, &svg::Options { precision, minify }).map(|(text, _)| text.into_bytes()))
    }
}
