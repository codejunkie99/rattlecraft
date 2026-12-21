//! The models of the adjustment layers, by layer id.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::PixelAdjustment;
use super::model::Adjustment;
use super::prepare::prepare;
use super::presets::Preset;
use super::simple::{from_simple, to_simple};
use crate::rt_core::doc::{AdjustmentParams as Simple, Document, Layer, LayerKind};
use crate::studio5::{AreaState, Chunk};

#[derive(Clone)]
struct Entry {
    model: Arc<Adjustment>,
    prepared: Arc<dyn PixelAdjustment>,
    /// The model before the last edit.
    previous: Option<Arc<Adjustment>>,
    /// The prepared previous model while the user looks at it.
    shown_previous: Option<Arc<dyn PixelAdjustment>>,
    /// The simplified values that belong to the model.
    simple: Simple,
}

#[derive(Clone, Default)]
pub struct State {
    entries: HashMap<u32, Entry>,
    /// Presets of the user. They are an application setting and not a part of the document.
    pub presets: Arc<Vec<Preset>>,
}

impl State {
    /// Returns the prepared adjustment of a layer. `None` means that the layer uses the
    /// parameters in `Layer.adjustment`.
    pub fn adjustment_for(&self, layer_id: u32) -> Option<Arc<dyn PixelAdjustment>> {
        let e = self.entries.get(&layer_id)?;
        Some(e.shown_previous.as_ref().unwrap_or(&e.prepared).clone())
    }

    /// The same as [`State::adjustment_for`], but `None` also if other code changed
    /// `Layer.adjustment` after the last edit of the model. The new values then win.
    pub fn adjustment_for_layer(&self, layer: &Layer) -> Option<Arc<dyn PixelAdjustment>> {
        self.entry(layer).and_then(|_| self.adjustment_for(layer.id))
    }

    fn entry(&self, layer: &Layer) -> Option<&Entry> {
        self.entries.get(&layer.id).filter(|e| layer.kind == LayerKind::Adjustment && e.simple == layer.adjustment)
    }

    /// The complete parameters of an adjustment layer. A layer with only simplified values gives
    /// a model with the same look.
    pub fn model(&self, layer: &Layer) -> Arc<Adjustment> {
        self.entry(layer).map_or_else(|| Arc::new(from_simple(layer.adjustment)), |e| e.model.clone())
    }

    /// Stores the model of a layer and writes the nearest simplified values into the layer. With
    /// `keep_previous`, the last model stays available for [`State::show_previous`].
    pub fn set_model(&mut self, layer: &mut Layer, model: Adjustment, keep_previous: bool) {
        let old = self.entry(layer).map(|e| (e.model.clone(), e.previous.clone()));
        let previous = match (old, keep_previous) {
            (Some((m, _)), true) => Some(m),
            (Some((_, p)), false) => p,
            (None, _) => None,
        };
        let simple = to_simple(&model);
        layer.adjustment = simple;
        let entry = Entry { prepared: prepare(&model), model: Arc::new(model), previous, shown_previous: None, simple };
        self.entries.insert(layer.id, entry);
    }

    /// Shows the look before the last edit, or the present look again. Returns false if the
    /// layer has no previous state.
    pub fn show_previous(&mut self, layer_id: u32, on: bool) -> bool {
        let Some(e) = self.entries.get_mut(&layer_id) else { return false };
        e.shown_previous = e.previous.as_ref().filter(|_| on).map(|p| prepare(p));
        e.previous.is_some()
    }

    pub fn shows_previous(&self, layer_id: u32) -> bool {
        self.entries.get(&layer_id).is_some_and(|e| e.shown_previous.is_some())
    }

    /// Copies the model of one layer to another layer, for a command that duplicates layers.
    pub fn copy_layer(&mut self, from: u32, to: u32) {
        if let Some(e) = self.entries.get(&from).cloned() {
            self.entries.insert(to, e);
        }
    }

    pub fn remove(&mut self, layer_id: u32) {
        self.entries.remove(&layer_id);
    }

    /// Removes the models of layers that are not in the document.
    pub fn prune(&mut self, doc: &Document) {
        self.entries.retain(|id, _| doc.layers.iter().any(|l| l.id == *id));
    }
}

const CHUNK: &str = "layers.json";

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.entries.clear();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.entries = snapshot.entries.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let mut ids: Vec<_> = self.entries.keys().copied().collect();
        ids.sort_unstable();
        let layers: Vec<Value> = ids.iter().map(|id| json!({"id": id, "model": self.entries[id].model.to_json()})).collect();
        vec![Chunk::new(CHUNK, json!({"version": 1, "layers": layers}).to_string().into_bytes())]
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        let Some(c) = chunks.iter().find(|c| c.name == CHUNK) else { return Ok(()) };
        let v: Value = serde_json::from_slice(&c.data).map_err(|e| format!("The adjustment data is damaged: {e}"))?;
        let layers = v["layers"].as_array().ok_or("The adjustment data has no list of layers")?;
        let mut entries = HashMap::new();
        for l in layers {
            let id = l["id"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("An adjustment has no layer id")?;
            let model = Adjustment::from_json(&l["model"])?;
            let simple = to_simple(&model);
            entries.insert(id, Entry { prepared: prepare(&model), model: Arc::new(model), previous: None, shown_previous: None, simple });
        }
        self.entries = entries;
        Ok(())
    }
}
