//! Meshes, materials and the PBR renderer for 3D layers.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use super::params::ParamSpec;
use super::{Area, AreaState, Chunk};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod brdf;
pub mod bvh;
pub mod commands;
pub mod env;
pub mod export;
pub mod extrude;
pub mod import;
pub mod material;
pub mod math;
pub mod mesh;
pub mod paint;
pub mod presets;
pub mod primitives;
pub mod project;
pub mod raster;
pub mod scene;
pub mod stage;
#[cfg(test)]
mod tests;
pub mod texture;
pub mod triangulate;
pub mod unwrap;

pub use commands::COMMANDS;
use scene::Scene;

/// The scenes of the document. The key is the id of the layer that shows the scene.
#[derive(Clone, Default)]
pub struct State {
    scenes: BTreeMap<u32, Arc<Scene>>,
}

impl State {
    pub fn scene(&self, layer: u32) -> Option<&Arc<Scene>> {
        self.scenes.get(&layer)
    }

    pub fn insert(&mut self, layer: u32, scene: Scene) {
        self.scenes.insert(layer, Arc::new(scene));
    }

    pub fn remove(&mut self, layer: u32) {
        self.scenes.remove(&layer);
    }

    /// The ids of the layers with a scene.
    pub fn layers(&self) -> impl Iterator<Item = u32> + '_ {
        self.scenes.keys().copied()
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.scenes.clear();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        project::save(&self.scenes)
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        self.scenes = project::load(chunks)?;
        Ok(())
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "scene3d"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, params)
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        import::is_model(name).then(|| commands::open_model(session, name, bytes))
    }
}
