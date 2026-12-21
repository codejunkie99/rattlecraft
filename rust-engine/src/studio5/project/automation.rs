//! Recorded actions and the data sets of template variables.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::text_engine::rasterize_type_layer;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedAction {
    pub id: String,
    pub params: Value,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NamedAction {
    pub name: String,
    pub steps: Vec<RecordedAction>,
}

pub fn default_action_sets() -> Vec<NamedAction> {
    vec![
        NamedAction {
            name: "Warm Sunset Grade".into(),
            steps: vec![
                RecordedAction { id: "image.autoTone".into(), params: json!({}), enabled: true },
                RecordedAction {
                    id: "image.adjustments.vibrance".into(),
                    params: json!({"vibrance": 28, "saturation": 10, "direct": true}),
                    enabled: true,
                },
                RecordedAction { id: "filter.lens.vignette".into(), params: json!({"strength": 38}), enabled: true },
            ],
        },
        NamedAction {
            name: "Crisp Web Prep".into(),
            steps: vec![
                RecordedAction { id: "image.adjustments.autoContrast".into(), params: json!({}), enabled: true },
                RecordedAction { id: "filter.sharpen.sharpen".into(), params: json!({}), enabled: true },
            ],
        },
        NamedAction {
            name: "B&W Editorial".into(),
            steps: vec![
                RecordedAction { id: "image.adjustments.blackAndWhite".into(), params: json!({"direct": true}), enabled: true },
                RecordedAction { id: "image.adjustments.autoContrast".into(), params: json!({}), enabled: true },
                RecordedAction { id: "filter.plugin.filmGrain".into(), params: json!({}), enabled: true },
            ],
        },
        NamedAction {
            name: "Orton Dream".into(),
            steps: vec![
                RecordedAction { id: "filter.plugin.ortonGlow".into(), params: json!({}), enabled: true },
                RecordedAction { id: "filter.lens.vignette".into(), params: json!({"strength": 28}), enabled: true },
            ],
        },
    ]
}

impl StudioSession {
    pub fn new_action_set(&mut self, name: String) {
        self.action_sets.push(NamedAction { name, steps: Vec::new() });
        self.active_action_idx = self.action_sets.len().saturating_sub(1);
        self.action_step_cursor = 0;
    }

    pub fn delete_action_set(&mut self, idx: usize) {
        if idx < self.action_sets.len() {
            self.action_sets.remove(idx);
            if self.active_action_idx >= self.action_sets.len() {
                self.active_action_idx = self.action_sets.len().saturating_sub(1);
            }
            self.action_step_cursor = 0;
        }
    }

    pub fn duplicate_active_action(&mut self) {
        if let Some(a) = self.action_sets.get(self.active_action_idx).cloned() {
            self.action_sets.push(NamedAction { name: format!("{} Copy", a.name), steps: a.steps });
            self.active_action_idx = self.action_sets.len().saturating_sub(1);
            self.action_step_cursor = 0;
        }
    }

    pub fn add_step_to_active_action(&mut self, cmd_id: String, params: Value) {
        if self.action_sets.is_empty() {
            self.new_action_set("Action 1".into());
        }
        if let Some(a) = self.action_sets.get_mut(self.active_action_idx) {
            a.steps.push(RecordedAction { id: cmd_id, params, enabled: true });
        }
    }

    pub fn toggle_action_step(&mut self, step_idx: usize) {
        if let Some(step) = self.action_sets.get_mut(self.active_action_idx).and_then(|a| a.steps.get_mut(step_idx)) {
            step.enabled = !step.enabled;
        }
    }

    pub fn move_action_step(&mut self, step_idx: usize, up: bool) {
        if let Some(a) = self.action_sets.get_mut(self.active_action_idx) {
            if up && step_idx > 0 && step_idx < a.steps.len() {
                a.steps.swap(step_idx, step_idx - 1);
            } else if !up && step_idx + 1 < a.steps.len() {
                a.steps.swap(step_idx, step_idx + 1);
            }
        }
    }

    pub fn delete_action_step(&mut self, step_idx: usize) {
        if let Some(a) = self.action_sets.get_mut(self.active_action_idx) {
            if step_idx < a.steps.len() {
                a.steps.remove(step_idx);
                if self.action_step_cursor >= a.steps.len() {
                    self.action_step_cursor = 0;
                }
            }
        }
    }

    /// Runs all enabled steps of an action as one undo step, and returns the number of steps.
    /// When a step fails, the document goes back to the state before the action.
    pub fn play_action_set(&mut self, idx: usize) -> Result<usize, String> {
        let act = self.action_sets.get(idx).cloned().ok_or("Action index out of range")?;
        let ran = self.transaction(&format!("Action: {}", act.name), |s| {
            let was_rec = std::mem::replace(&mut s.recording, false);
            let mut ran = 0;
            for step in act.steps.iter().filter(|s| s.enabled && !s.id.starts_with("actions.")) {
                s.dispatch(&step.id, &step.params).map_err(|e| format!("Step {} ({}): {e}", ran + 1, step.id))?;
                ran += 1;
            }
            s.recording = was_rec;
            Ok(ran)
        })?;
        self.action_step_cursor = 0;
        Ok(ran)
    }

    pub fn step_active_action(&mut self) -> Result<Option<String>, String> {
        let Some(act) = self.action_sets.get(self.active_action_idx).cloned() else {
            return Ok(None);
        };
        if act.steps.is_empty() {
            return Ok(None);
        }
        let mut i = self.action_step_cursor % act.steps.len();
        for _ in 0..act.steps.len() {
            let st = &act.steps[i];
            i = (i + 1) % act.steps.len();
            if st.enabled && !st.id.starts_with("actions.") {
                let was_rec = std::mem::replace(&mut self.recording, false);
                let result = self.dispatch(&st.id, &st.params);
                self.recording = was_rec;
                result?;
                self.action_step_cursor = i;
                return Ok(Some(st.id.clone()));
            }
        }
        Ok(None)
    }

    pub fn export_actions_json(&self, path: &str) -> Result<usize, String> {
        let bytes = serde_json::to_vec_pretty(&self.action_sets).map_err(|e| e.to_string())?;
        self.io.write(path, &bytes)?;
        Ok(bytes.len())
    }

    pub fn import_actions_json(&mut self, path: &str) -> Result<usize, String> {
        let bytes = self.io.read(path)?;
        let parsed: Vec<NamedAction> = serde_json::from_slice(&bytes).map_err(|e| format!("Invalid actions JSON: {e}"))?;
        let n = parsed.len();
        if n > 0 {
            self.action_sets = parsed;
            self.active_action_idx = 0;
            self.action_step_cursor = 0;
        }
        Ok(n)
    }

    /// Writes the values of a data set into the type layers and the visibility flags.
    pub fn apply_data_set_idx(&mut self, di: usize) {
        let Some(ds) = self.data_sets.get(di).cloned() else { return };
        self.push_history(format!("Data Set: {}", ds.name));
        self.active_data_set = di;
        for tv in &self.variables {
            let Some(val) = ds.values.get(&tv.var_name) else { continue };
            let Some(li) = self.doc.find_layer_index(tv.layer_id) else { continue };
            if tv.is_visibility {
                self.doc.layers[li].flags.visible = matches!(val.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "show");
            } else if let Some(spec) = self.type_specs.get_mut(&tv.layer_id) {
                spec.text = val.clone();
                let l = &mut self.doc.layers[li];
                l.pixels = Surface::blank(self.doc.w, self.doc.h);
                rasterize_type_layer(&mut l.pixels, spec);
            }
        }
        self.touch();
    }

    /// Writes one PNG file for each data set and returns the paths. The document does not change.
    pub fn export_all_data_sets(&mut self, out_dir: impl AsRef<std::path::Path>) -> Result<Vec<String>, String> {
        if self.data_sets.is_empty() {
            return Err("No Data Sets defined".into());
        }
        let dir = self.io.create_dir_all(out_dir)?;
        self.without_change(|s| {
            let mut used = HashSet::new();
            let mut written = Vec::with_capacity(s.data_sets.len());
            for i in 0..s.data_sets.len() {
                s.apply_data_set_idx(i);
                let ascii = |c: char| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' };
                let mut slug: String = s.data_sets[i].name.chars().map(ascii).collect();
                // Two names can give the same file name, for example names in another script.
                if slug.is_empty() || !used.insert(slug.clone()) {
                    slug = format!("{slug}_{}", i + 1);
                    used.insert(slug.clone());
                }
                let (path, _) = s.save_path(dir.join(format!("{slug}.png")), &json!({}))?;
                written.push(path.to_string_lossy().into_owned());
            }
            Ok(written)
        })
    }
}
