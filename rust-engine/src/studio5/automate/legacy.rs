//! Keeps the first versions of the action list, the variables and the data sets up to date.
//!
//! The session has simple lists: `action_sets`, `variables` and `data_sets`. Other code reads
//! and changes these lists directly. The state of this area has the complete data. [`pull`]
//! runs before each command and takes over a change that other code made. [`push`] runs after
//! each command and writes the simple form back.

use std::sync::Arc;

use super::State;
use super::model::{Action, ActionRef, ActionSet, Library, Step, StepPath, Steps};
use super::variables::{VarKind, Variable};
use crate::color_modes::{DataSet, TemplateVar};
use crate::session::{NamedAction, RecordedAction, StudioSession};

/// The simple form that the last [`push`] wrote. A difference is a change by other code.
#[derive(Clone, Debug, Default)]
pub struct Mirror {
    actions: Arc<Vec<NamedAction>>,
    active: usize,
    variables: Arc<Vec<TemplateVar>>,
    data_sets: Arc<Vec<DataSet>>,
    active_data_set: usize,
}

impl Mirror {
    /// A new document has no variables and no data sets.
    pub fn forget_document(&mut self) {
        self.variables = Arc::default();
        self.data_sets = Arc::default();
        self.active_data_set = 0;
    }
}

fn simple_step(s: &Step) -> RecordedAction {
    RecordedAction { id: s.id().to_string(), params: s.params_json(), enabled: s.enabled }
}

fn simple(lib: &Library) -> Vec<NamedAction> {
    lib.iter().map(|(_, _, a)| NamedAction { name: a.name.clone(), steps: a.steps.iter().map(simple_step).collect() }).collect()
}

fn same_step(a: &RecordedAction, b: &RecordedAction) -> bool {
    a.id == b.id && a.params == b.params
}

fn same_steps(a: &[RecordedAction], b: &[RecordedAction]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_step(a, b) && a.enabled == b.enabled)
}

fn same_actions(a: &[NamedAction], b: &[NamedAction]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.name == b.name && same_steps(&a.steps, &b.steps))
}

/// Takes over the steps of the simple form. A step that did not change keeps its dialog switch.
fn merge_steps(old: &Steps, old_simple: &[RecordedAction], new: &[RecordedAction]) -> Steps {
    let mut used = vec![false; old.len()];
    let steps = new
        .iter()
        .map(|n| {
            let known = (0..old.len()).find(|&i| !used[i] && same_step(&old_simple[i], n));
            let mut step = match known {
                Some(i) => {
                    used[i] = true;
                    old[i].clone()
                }
                // A control step with wrong data becomes a command that does not exist. The
                // player reports it.
                None => Step::from_parts(&n.id, &n.params).unwrap_or_else(|_| Step::command(n.id.clone(), n.params.clone())),
            };
            step.enabled = n.enabled;
            step
        })
        .collect();
    Arc::new(steps)
}

/// Builds the library from the simple list. An action keeps its set, key and color.
fn merge_library(old: &Library, old_simple: &[NamedAction], new: &[NamedAction]) -> Library {
    let places: Vec<ActionRef> = old.iter().map(|(at, _, _)| at).collect();
    let mut used = vec![false; places.len()];
    let mut found: Vec<Option<usize>> = vec![None; new.len()];
    // An identical action comes first, then an action with the same name.
    for exact in [true, false] {
        for (n, slot) in new.iter().zip(found.iter_mut()).filter(|(_, slot)| slot.is_none()) {
            let hit = (0..places.len()).find(|&i| !used[i] && old_simple[i].name == n.name && (!exact || same_steps(&old_simple[i].steps, &n.steps)));
            if let Some(i) = hit {
                used[i] = true;
                *slot = Some(i);
            }
        }
    }
    let nothing_left = found.iter().all(|f| f.is_none());
    let mut sets: Vec<ActionSet> = if nothing_left && !new.is_empty() {
        vec![ActionSet { name: if old.sets.is_empty() { "Default Actions" } else { "Actions" }.into(), actions: Vec::new() }]
    } else {
        old.sets.iter().map(|s| ActionSet { name: s.name.clone(), actions: Vec::new() }).collect()
    };
    if sets.is_empty() && !new.is_empty() {
        sets.push(ActionSet { name: "Actions".into(), actions: Vec::new() });
    }
    // A new action goes into the set of the action before it.
    let mut set = found.iter().flatten().next().map_or(0, |i| places[*i].set);
    for (n, hit) in new.iter().zip(&found) {
        let action = match hit {
            Some(i) => {
                set = places[*i].set;
                let before = old.get(places[*i]).cloned().unwrap_or_default();
                let steps = merge_steps(&before.steps, &old_simple[*i].steps, &n.steps);
                Action { steps, ..before }
            }
            None => Action { name: n.name.clone(), steps: merge_steps(&Steps::default(), &[], &n.steps), ..Action::default() },
        };
        sets[set].actions.push(action);
    }
    Library { sets }
}

/// Takes over changes that other code made in the simple lists.
pub fn pull(session: &mut StudioSession) {
    let state = &mut session.v5.automate;
    if !same_actions(&session.action_sets, &state.mirror.actions) {
        let old_simple = simple(&state.library);
        state.library = Arc::new(merge_library(&state.library, &old_simple, &session.action_sets));
        state.cursor = StepPath(vec![0]);
        state.set_active_flat(session.active_action_idx);
    } else if session.active_action_idx != state.mirror.active {
        state.set_active_flat(session.active_action_idx);
        state.cursor = StepPath(vec![0]);
    }
    if session.variables != *state.mirror.variables {
        let old = state.variables.clone();
        let new = session.variables.iter().map(|v| {
            let known = old.iter().find(|o| o.layer == v.layer_id && o.name == v.var_name && (o.kind == VarKind::Visibility) == v.is_visibility);
            known.cloned().unwrap_or_else(|| Variable {
                name: v.var_name.clone(),
                layer: v.layer_id,
                kind: if v.is_visibility { VarKind::Visibility } else { VarKind::Text },
            })
        });
        state.variables = Arc::new(new.collect());
    }
    if session.data_sets != *state.mirror.data_sets {
        state.data_sets = Arc::new(session.data_sets.clone());
    }
    if session.active_data_set != state.mirror.active_data_set {
        state.active_data_set = session.active_data_set;
    }
}

/// Writes the simple form of the state into the session.
pub fn push(session: &mut StudioSession) {
    let state = &mut session.v5.automate;
    let actions = simple(&state.library);
    if !same_actions(&actions, &session.action_sets) {
        session.action_sets = actions.clone();
    }
    if !same_actions(&actions, &state.mirror.actions) {
        state.mirror.actions = Arc::new(actions);
    }
    session.active_action_idx = state.active_flat();
    state.mirror.active = session.active_action_idx;
    let variables: Vec<TemplateVar> = state
        .variables
        .iter()
        .map(|v| TemplateVar { layer_id: v.layer, var_name: v.name.clone(), is_visibility: v.kind == VarKind::Visibility })
        .collect();
    if variables != session.variables {
        session.variables = variables.clone();
    }
    if variables != *state.mirror.variables {
        state.mirror.variables = Arc::new(variables);
    }
    if *state.data_sets != session.data_sets {
        session.data_sets = state.data_sets.to_vec();
    }
    state.mirror.data_sets = state.data_sets.clone();
    session.active_data_set = state.active_data_set;
    state.mirror.active_data_set = state.active_data_set;
}

impl State {
    /// The position of the active action in the list of all actions.
    pub fn active_flat(&self) -> usize {
        self.library.flat_index(self.active)
    }

    fn set_active_flat(&mut self, index: usize) {
        if let Some(at) = self.library.from_flat(index) {
            self.active = at;
        } else {
            let last = self.library.len().checked_sub(1).and_then(|i| self.library.from_flat(i));
            self.active = last.unwrap_or_default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{FunctionKey, StepKind};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::json;

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 8, 8, Rgba8::white());
        pull(&mut s);
        push(&mut s);
        s
    }

    #[test]
    fn the_default_actions_come_from_the_session() {
        let s = session();
        let lib = &s.v5.automate.library;
        assert_eq!((lib.sets.len(), lib.sets[0].name.as_str(), lib.sets[0].actions.len()), (1, "Default Actions", 4));
        assert_eq!(s.action_sets.len(), 4);
        assert_eq!(lib.sets[0].actions[1].steps[1].id(), "filter.sharpen.sharpen");
    }

    #[test]
    fn changes_by_other_code_keep_the_extra_data() {
        let mut s = session();
        {
            let lib = Arc::make_mut(&mut s.v5.automate.library);
            lib.sets.insert(0, ActionSet { name: "First".into(), actions: vec![Action::new("Mine", vec![Step::command("image.trim", json!({}))])] });
            let a = &mut lib.sets[1].actions[2];
            a.key = Some(FunctionKey::parse("F4").unwrap());
            a.color = 3;
            Arc::make_mut(&mut a.steps)[1].dialog = true;
        }
        push(&mut s);
        assert_eq!(s.action_sets.len(), 5);
        assert_eq!(s.action_sets[0].name, "Mine");
        // Other code deletes one action, adds a step to another one and selects it.
        s.delete_action_set(1);
        s.active_action_idx = 2;
        s.add_step_to_active_action("image.trim".into(), json!({}));
        s.toggle_action_step(0);
        pull(&mut s);
        let st = &s.v5.automate;
        assert_eq!(st.library.sets.iter().map(|s| s.actions.len()).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(st.active, ActionRef { set: 1, action: 1 });
        let a = st.library.get(st.active).unwrap();
        assert_eq!((a.name.as_str(), a.color, a.key.unwrap().number), ("B&W Editorial", 3, 4));
        assert_eq!(a.steps.len(), 4);
        assert!(!a.steps[0].enabled && a.steps[1].dialog && a.steps[3].id() == "image.trim");
        // A new list from an import of the first version replaces everything.
        s.action_sets = vec![NamedAction {
            name: "New".into(),
            steps: vec![RecordedAction { id: "actions.step.stop".into(), params: json!({"message": "m"}), enabled: true }],
        }];
        s.active_action_idx = 0;
        pull(&mut s);
        let st = &s.v5.automate;
        assert_eq!((st.library.sets.len(), st.library.len()), (1, 1));
        assert!(matches!(st.library.sets[0].actions[0].steps[0].kind, StepKind::Stop { .. }));
        // An empty list is also a change.
        s.action_sets.clear();
        pull(&mut s);
        push(&mut s);
        assert!(s.v5.automate.library.is_empty() && s.action_sets.is_empty());
        s.new_action_set("Again".into());
        pull(&mut s);
        assert_eq!(s.v5.automate.library.len(), 1);
    }

    #[test]
    fn variables_and_data_sets_follow_both_sides() {
        let mut s = session();
        s.variables.push(TemplateVar { layer_id: 1, var_name: "v".into(), is_visibility: true });
        s.data_sets.push(DataSet { name: "D".into(), values: Default::default() });
        pull(&mut s);
        push(&mut s);
        assert_eq!(s.v5.automate.variables[0].kind, VarKind::Visibility);
        assert_eq!(s.v5.automate.data_sets.len(), 1);
        Arc::make_mut(&mut s.v5.automate.data_sets).clear();
        push(&mut s);
        assert!(s.data_sets.is_empty());
        let doc = crate::rt_core::doc::Document::new(4, 4, Rgba8::white());
        s.replace_document(doc, "n", None);
        pull(&mut s);
        assert!(s.v5.automate.variables.is_empty() && s.v5.automate.data_sets.is_empty());
        assert_eq!(s.v5.automate.library.len(), 4, "actions stay on a new document");
    }
}
