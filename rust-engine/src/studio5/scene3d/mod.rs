//! Meshes, materials, the PBR renderer and texture painting.

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub mod brdf;
pub mod bvh;
pub mod env;
pub mod extrude;
pub mod material;
pub mod math;
pub mod mesh;
pub mod primitives;
pub mod raster;
pub mod scene;
pub mod stage;
pub mod texture;
pub mod triangulate;

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "scene3d"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
