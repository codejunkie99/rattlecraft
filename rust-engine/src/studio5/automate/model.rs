//! Sets, actions and steps, and their JSON form.
//!
//! A step list is in an `Arc`, because the player keeps a part of an action while the user
//! can already edit it, and because each undo step clones the session state.
//!
//! The JSON form is an extension of the first action format of the program: an array of
//! actions with `name` and `steps`, and steps with `id`, `params` and `enabled`. Control
//! steps have an id that starts with `actions.step.`. An older version skips these ids.

use std::fmt;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::expr::Expr;

pub type Steps = Arc<Vec<Step>>;

pub const ID_STOP: &str = "actions.step.stop";
pub const ID_PATH: &str = "actions.step.path";
pub const ID_IF: &str = "actions.step.if";
pub const ID_LOOP: &str = "actions.step.loop";
pub const ID_EVENT: &str = "actions.step.event";
pub const ID_PLAY: &str = "actions.play";

/// Deepest nesting of conditions and loops in one action.
pub const MAX_NESTING: usize = 16;
/// Limits for one file with actions.
pub const MAX_ACTIONS: usize = 10_000;
pub const MAX_STEPS: usize = 100_000;
pub const MAX_NAME: usize = 255;
/// The highest limit of one loop.
pub const MAX_LOOP: u32 = 1_000_000;
pub const DEFAULT_LOOP: u32 = 1000;

/// The names of the button colors, in the order of the Photoshop color index.
pub const COLORS: &[&str] = &["none", "red", "orange", "yellow", "green", "blue", "violet", "gray"];

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub kind: StepKind,
    /// A disabled step stays in the action, but the player does not run it.
    pub enabled: bool,
    /// The player stops before this step, so that the user can change the parameters.
    pub dialog: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    /// One command of the catalog. `actions.play` runs another action.
    Command {
        id: String,
        params: Value,
    },
    /// A message to the user. Playback pauses here.
    Stop {
        message: String,
        allow_continue: bool,
    },
    /// Adds a path to the document.
    Path(PathStep),
    If {
        condition: String,
        then: Steps,
        otherwise: Steps,
    },
    /// Runs `body` a number of times, or while a condition is true. `max` always limits it.
    Loop {
        count: Option<String>,
        condition: Option<String>,
        max: u32,
        body: Steps,
    },
    /// An event of a Photoshop action that has no equal command here. The player skips it.
    Event(Arc<EventStep>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PathStep {
    pub name: String,
    pub closed: bool,
    /// x, y, and the two handles as offsets: in dx, in dy, out dx, out dy.
    pub nodes: Vec<[f32; 6]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventStep {
    /// The name for the user, for example "Set Layer Styles".
    pub name: String,
    /// The event id: four characters, or a text id.
    pub code: String,
    /// The descriptor of the event in Photoshop form.
    pub descriptor: Vec<u8>,
}

/// A function key with modifiers, for example Shift+F3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionKey {
    pub number: u8,
    pub shift: bool,
    /// Ctrl on Windows and Linux, Cmd on macOS.
    pub command: bool,
}

impl FunctionKey {
    pub fn parse(s: &str) -> Result<Self, String> {
        let bad =
            || format!("`{}` is not a function key. Use F1 to F15, for example `F2` or `Shift+Ctrl+F2`.", s.chars().take(40).collect::<String>());
        let mut key = Self { number: 0, shift: false, command: false };
        for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "shift" => key.shift = true,
                "ctrl" | "cmd" | "command" | "control" => key.command = true,
                p => {
                    let n: u8 = p.strip_prefix('f').and_then(|n| n.parse().ok()).ok_or_else(bad)?;
                    if !(1..=15).contains(&n) || key.number != 0 {
                        return Err(bad());
                    }
                    key.number = n;
                }
            }
        }
        if key.number == 0 { Err(bad()) } else { Ok(key) }
    }
}

impl fmt::Display for FunctionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}F{}", if self.shift { "Shift+" } else { "" }, if self.command { "Ctrl+" } else { "" }, self.number)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Action {
    pub name: String,
    pub steps: Steps,
    pub key: Option<FunctionKey>,
    /// Index into [`COLORS`]. The UI uses it in the button mode.
    pub color: u8,
}

impl Action {
    pub fn new(name: impl Into<String>, steps: Vec<Step>) -> Self {
        Self { name: name.into(), steps: Arc::new(steps), key: None, color: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ActionSet {
    pub name: String,
    pub actions: Vec<Action>,
}

/// The position of an action: set and action, from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ActionRef {
    pub set: usize,
    pub action: usize,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Library {
    pub sets: Vec<ActionSet>,
}

impl Library {
    pub fn get(&self, at: ActionRef) -> Option<&Action> {
        self.sets.get(at.set)?.actions.get(at.action)
    }

    pub fn get_mut(&mut self, at: ActionRef) -> Option<&mut Action> {
        self.sets.get_mut(at.set)?.actions.get_mut(at.action)
    }

    pub fn len(&self) -> usize {
        self.sets.iter().map(|s| s.actions.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The position of an action in the list of all actions.
    pub fn flat_index(&self, at: ActionRef) -> usize {
        self.sets.iter().take(at.set).map(|s| s.actions.len()).sum::<usize>() + at.action
    }

    pub fn from_flat(&self, mut index: usize) -> Option<ActionRef> {
        for (set, s) in self.sets.iter().enumerate() {
            if index < s.actions.len() {
                return Some(ActionRef { set, action: index });
            }
            index -= s.actions.len();
        }
        None
    }

    pub fn iter(&self) -> impl Iterator<Item = (ActionRef, &ActionSet, &Action)> {
        self.sets.iter().enumerate().flat_map(|(set, s)| s.actions.iter().enumerate().map(move |(action, a)| (ActionRef { set, action }, s, a)))
    }

    pub fn find_set(&self, name: &str) -> Option<usize> {
        self.sets.iter().position(|s| s.name == name).or_else(|| self.sets.iter().position(|s| same_text(&s.name, name)))
    }

    /// Finds an action by name. The set limits the search. An exact match wins against a match
    /// with another letter case.
    pub fn find(&self, set: Option<&str>, name: &str) -> Option<ActionRef> {
        let inside = |s: &ActionSet| set.is_none_or(|w| same_text(&s.name, w));
        let exact = self.iter().find(|(_, s, a)| inside(s) && a.name == name);
        exact.or_else(|| self.iter().find(|(_, s, a)| inside(s) && same_text(&a.name, name))).map(|(at, _, _)| at)
    }
}

pub fn same_text(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// The address of a step. An address is `[step]`, or `[step, branch, step, …]` for a step in a
/// condition or a loop. Branch 0 is the first list and branch 1 is the "else" list.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct StepPath(pub Vec<usize>);

impl StepPath {
    pub fn parse(v: &Value) -> Result<Self, String> {
        let bad = || "A step address is a number such as 3, or a text such as \"3.0.1\" (step, branch, step)".to_string();
        let one = |v: &Value| v.as_u64().filter(|n| *n <= MAX_STEPS as u64).map(|n| n as usize);
        let list = match v {
            Value::Number(_) => vec![one(v).ok_or_else(bad)?],
            Value::Array(a) if a.len() <= MAX_NESTING * 2 + 1 => a.iter().map(one).collect::<Option<Vec<_>>>().ok_or_else(bad)?,
            Value::String(s) if s.len() <= 200 => {
                s.split('.').map(|p| p.trim().parse::<usize>().ok().filter(|n| *n <= MAX_STEPS)).collect::<Option<Vec<_>>>().ok_or_else(bad)?
            }
            _ => return Err(bad()),
        };
        if list.len() % 2 == 1 { Ok(Self(list)) } else { Err(bad()) }
    }

    pub fn child(&self, branch: usize, step: usize) -> Self {
        let mut v = self.0.clone();
        v.extend([branch, step]);
        Self(v)
    }

    /// The address for a message to the user. It counts from 1: `4`, `4.2` or `4.else.2`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        for (i, n) in self.0.iter().enumerate() {
            match i % 2 {
                0 => out.push_str(&(n + 1).to_string()),
                _ if *n == 0 => out.push('.'),
                _ => out.push_str(".else."),
            }
        }
        out
    }

    pub fn to_json(&self) -> Value {
        if self.0.len() == 1 { json!(self.0[0]) } else { json!(self.to_string()) }
    }
}

impl fmt::Display for StepPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, n) in self.0.iter().enumerate() {
            write!(f, "{}{n}", if i == 0 { "" } else { "." })?;
        }
        Ok(())
    }
}

/// The step at an address.
pub fn step_at<'a>(steps: &'a Steps, path: &StepPath) -> Option<&'a Step> {
    let (list, index) = list_at(steps, path)?;
    list.get(index)
}

/// The list that has the step at an address, and the index in this list. The index can be the
/// length of the list. This is the address for a new last step.
pub fn list_at<'a>(steps: &'a Steps, path: &StepPath) -> Option<(&'a Steps, usize)> {
    let mut list = steps;
    let mut p = path.0.as_slice();
    while let [index, branch, rest @ ..] = p {
        list = list.get(*index)?.branch(*branch)?;
        p = rest;
    }
    p.first().filter(|i| **i <= list.len()).map(|i| (list, *i))
}

pub fn list_at_mut<'a>(steps: &'a mut Steps, path: &StepPath) -> Option<(&'a mut Vec<Step>, usize)> {
    let mut list = steps;
    let mut p = path.0.as_slice();
    while let [index, branch, rest @ ..] = p {
        list = Arc::make_mut(list).get_mut(*index)?.branch_mut(*branch)?;
        p = rest;
    }
    let index = *p.first()?;
    let list = Arc::make_mut(list);
    (index <= list.len()).then_some((list, index))
}

/// One line of the step list in the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: StepPath,
    /// Nesting level. Steps of a condition have the depth of the condition plus 1.
    pub depth: usize,
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub dialog: bool,
    /// The step is in the "else" part of its parent.
    pub in_else: bool,
}

/// All steps in one list, with the steps of conditions and loops below their parent.
pub fn rows(steps: &Steps) -> Vec<Row> {
    fn walk(steps: &Steps, base: &StepPath, branch: Option<usize>, depth: usize, out: &mut Vec<Row>) {
        for (i, s) in steps.iter().enumerate() {
            let path = match branch {
                None => StepPath(vec![i]),
                Some(b) => base.child(b, i),
            };
            out.push(Row {
                path: path.clone(),
                depth,
                id: s.id().to_string(),
                label: s.label(),
                enabled: s.enabled,
                dialog: s.dialog,
                in_else: branch == Some(1),
            });
            for b in 0..2 {
                if let Some(inner) = s.branch(b) {
                    walk(inner, &path, Some(b), depth + 1, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(steps, &StepPath::default(), None, 0, &mut out);
    out
}

/// The number of steps, with the steps in conditions and loops.
pub fn count_steps(steps: &Steps) -> usize {
    steps.iter().map(|s| 1 + (0..2).filter_map(|b| s.branch(b)).map(count_steps).sum::<usize>()).sum()
}

/// The deepest nesting: 1 for a list without conditions and loops.
pub fn nesting(steps: &Steps) -> usize {
    1 + steps.iter().flat_map(|s| (0..2).filter_map(|b| s.branch(b)).map(nesting)).max().unwrap_or(0)
}

impl Step {
    pub fn new(kind: StepKind) -> Self {
        Self { kind, enabled: true, dialog: false }
    }

    pub fn command(id: impl Into<String>, params: Value) -> Self {
        Self::new(StepKind::Command { id: id.into(), params })
    }

    pub fn id(&self) -> &str {
        match &self.kind {
            StepKind::Command { id, .. } => id,
            StepKind::Stop { .. } => ID_STOP,
            StepKind::Path(_) => ID_PATH,
            StepKind::If { .. } => ID_IF,
            StepKind::Loop { .. } => ID_LOOP,
            StepKind::Event(_) => ID_EVENT,
        }
    }

    pub fn branch(&self, index: usize) -> Option<&Steps> {
        match (&self.kind, index) {
            (StepKind::If { then, .. }, 0) => Some(then),
            (StepKind::If { otherwise, .. }, 1) => Some(otherwise),
            (StepKind::Loop { body, .. }, 0) => Some(body),
            _ => None,
        }
    }

    pub fn branch_mut(&mut self, index: usize) -> Option<&mut Steps> {
        match (&mut self.kind, index) {
            (StepKind::If { then, .. }, 0) => Some(then),
            (StepKind::If { otherwise, .. }, 1) => Some(otherwise),
            (StepKind::Loop { body, .. }, 0) => Some(body),
            _ => None,
        }
    }

    /// A short description for the UI.
    pub fn label(&self) -> String {
        match &self.kind {
            StepKind::Command { id, params } if id == ID_PLAY => {
                format!("Play \"{}\"", params.get("name").and_then(|v| v.as_str()).unwrap_or("?"))
            }
            StepKind::Command { id, .. } => match crate::session::command_catalog().iter().find(|c| c.id == id) {
                Some(c) => c.label.trim_end_matches('…').trim_end_matches("...").to_string(),
                None => format!("{id} (not available)"),
            },
            StepKind::Stop { message, .. } => format!("Stop: {}", message.chars().take(60).collect::<String>()),
            StepKind::Path(p) => format!("Path \"{}\" ({} points)", p.name, p.nodes.len()),
            StepKind::If { condition, .. } => format!("If {condition}"),
            StepKind::Loop { count: Some(c), condition: None, .. } => format!("Repeat {c} times"),
            StepKind::Loop { count, condition, .. } => {
                let c = condition.as_deref().unwrap_or("true");
                match count {
                    Some(n) => format!("Repeat while {c}, not more than {n} times"),
                    None => format!("Repeat while {c}"),
                }
            }
            StepKind::Event(e) => format!("{} (Photoshop event, not available)", e.name),
        }
    }

    /// The parameters in JSON. Control steps have their data here.
    pub fn params_json(&self) -> Value {
        match &self.kind {
            StepKind::Command { params, .. } => params.clone(),
            StepKind::Stop { message, allow_continue } => json!({"message": message, "allowContinue": allow_continue}),
            StepKind::Path(p) => json!({"name": p.name, "closed": p.closed, "nodes": p.nodes}),
            StepKind::If { condition, then, otherwise } => {
                json!({"condition": condition, "then": steps_json(then), "else": steps_json(otherwise)})
            }
            StepKind::Loop { count, condition, max, body } => {
                let mut m = Map::new();
                if let Some(c) = count {
                    m.insert("count".into(), c.parse::<u32>().map_or_else(|_| json!(c), |n| json!(n)));
                }
                if let Some(c) = condition {
                    m.insert("while".into(), json!(c));
                }
                m.insert("max".into(), json!(max));
                m.insert("steps".into(), steps_json(body));
                Value::Object(m)
            }
            StepKind::Event(e) => json!({"event": e.name, "code": e.code, "descriptor": hex(&e.descriptor)}),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), json!(self.id()));
        m.insert("params".into(), self.params_json());
        m.insert("enabled".into(), json!(self.enabled));
        if self.dialog {
            m.insert("dialog".into(), json!(true));
        }
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Result<Self, String> {
        Reader { steps: 0 }.step(v, 0)
    }

    /// Makes a step from an id and its parameters. An id of a control step gives this control
    /// step, with a check of its data.
    pub fn from_parts(id: &str, params: &Value) -> Result<Self, String> {
        Self::from_json(&json!({"id": id, "params": params}))
    }
}

pub fn steps_json(steps: &Steps) -> Value {
    Value::Array(steps.iter().map(Step::to_json).collect())
}

fn hex(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
        s.push(char::from_digit((b & 15) as u32, 16).unwrap_or('0'));
    }
    s
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16);
    b.chunks_exact(2).map(|p| Some((digit(p[0])? * 16 + digit(p[1])?) as u8)).collect()
}

/// Reads steps with limits for the complete file.
struct Reader {
    steps: usize,
}

impl Reader {
    fn list(&mut self, v: Option<&Value>, key: &str, depth: usize) -> Result<Steps, String> {
        let Some(v) = v.filter(|v| !v.is_null()) else { return Ok(Steps::default()) };
        let a = v.as_array().ok_or_else(|| format!("`{key}` must be a list of steps"))?;
        let mut out = Vec::with_capacity(a.len().min(1024));
        for (i, s) in a.iter().enumerate() {
            out.push(self.step(s, depth).map_err(|e| format!("{key}, step {}: {e}", i + 1))?);
        }
        Ok(Arc::new(out))
    }

    fn step(&mut self, v: &Value, depth: usize) -> Result<Step, String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(format!("More than {MAX_STEPS} steps"));
        }
        if depth > MAX_NESTING {
            return Err(format!("More than {MAX_NESTING} levels of conditions and loops"));
        }
        let id = v.get("id").and_then(|v| v.as_str()).ok_or("A step needs an `id`")?;
        if id.is_empty() || id.len() > MAX_NAME || id.chars().any(|c| c.is_control()) {
            return Err("The `id` of a step is not valid".into());
        }
        let empty = json!({});
        let p = match v.get("params") {
            None | Some(Value::Null) => &empty,
            Some(p @ Value::Object(_)) => p,
            Some(_) => return Err("`params` must be an object".into()),
        };
        let text = |key: &str| -> Result<Option<String>, String> {
            match p.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(Value::Number(n)) => Ok(Some(n.to_string())),
                Some(Value::Bool(b)) => Ok(Some(b.to_string())),
                Some(_) => Err(format!("`{key}` must be a text")),
            }
        };
        let kind = match id {
            ID_STOP => StepKind::Stop {
                message: text("message")?.unwrap_or_default().chars().take(4000).collect(),
                allow_continue: p.get("allowContinue").and_then(|v| v.as_bool()).unwrap_or(true),
            },
            ID_IF => {
                let condition = text("condition")?.ok_or("Missing `condition`")?;
                Expr::parse(&condition)?;
                StepKind::If {
                    condition,
                    then: self.list(p.get("then"), "then", depth + 1)?,
                    otherwise: self.list(p.get("else"), "else", depth + 1)?,
                }
            }
            ID_LOOP => {
                let (count, condition) = (text("count")?, text("while")?);
                if count.is_none() && condition.is_none() {
                    return Err("A loop needs `count` or `while`".into());
                }
                for e in [&count, &condition].into_iter().flatten() {
                    Expr::parse(e)?;
                }
                let max = match p.get("max") {
                    None | Some(Value::Null) => DEFAULT_LOOP,
                    Some(v) => {
                        v.as_u64().filter(|n| (1..=MAX_LOOP as u64).contains(n)).ok_or_else(|| format!("`max` must be between 1 and {MAX_LOOP}"))?
                            as u32
                    }
                };
                StepKind::Loop { count, condition, max, body: self.list(p.get("steps"), "steps", depth + 1)? }
            }
            ID_PATH => StepKind::Path(path_step(p)?),
            ID_EVENT => StepKind::Event(Arc::new(EventStep {
                name: text("event")?.unwrap_or_default(),
                code: text("code")?.ok_or("Missing `code`")?,
                descriptor: unhex(p.get("descriptor").and_then(|v| v.as_str()).unwrap_or("")).ok_or("`descriptor` must be hexadecimal")?,
            })),
            _ => StepKind::Command { id: id.to_string(), params: p.clone() },
        };
        Ok(Step {
            kind,
            enabled: v.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            dialog: v.get("dialog").and_then(|v| v.as_bool()).unwrap_or(false),
        })
    }

    fn action(&mut self, v: &Value) -> Result<Action, String> {
        let name = v.get("name").and_then(|v| v.as_str()).ok_or("An action needs a `name`")?;
        let steps = self.list(v.get("steps"), "steps", 0).map_err(|e| format!("Action \"{name}\", {e}"))?;
        let key = match v.get("functionKey").and_then(|v| v.as_str()) {
            Some(k) => Some(FunctionKey::parse(k)?),
            None => None,
        };
        let color = match v.get("color").and_then(|v| v.as_str()) {
            Some(c) => color_index(c)?,
            None => 0,
        };
        Ok(Action { name: check_name(name)?, steps, key, color })
    }
}

fn path_step(p: &Value) -> Result<PathStep, String> {
    let nodes = p.get("nodes").and_then(|v| v.as_array()).ok_or("A path needs `nodes`")?;
    if nodes.is_empty() || nodes.len() > 20_000 {
        return Err("A path needs 1 to 20000 points".into());
    }
    let mut out = Vec::with_capacity(nodes.len());
    for n in nodes {
        let bad = "A point of a path is [x, y] or [x, y, inDx, inDy, outDx, outDy]";
        let a = n.as_array().filter(|a| a.len() == 2 || a.len() == 6).ok_or(bad)?;
        let mut node = [0f32; 6];
        for (slot, v) in node.iter_mut().zip(a) {
            *slot = v.as_f64().map(|f| f as f32).filter(|f| f.is_finite() && f.abs() <= 1.0e6).ok_or(bad)?;
        }
        out.push(node);
    }
    Ok(PathStep {
        name: check_name(p.get("name").and_then(|v| v.as_str()).unwrap_or("Path"))?,
        closed: p.get("closed").and_then(|v| v.as_bool()).unwrap_or(false),
        nodes: out,
    })
}

pub fn color_index(name: &str) -> Result<u8, String> {
    COLORS
        .iter()
        .position(|c| c.eq_ignore_ascii_case(name))
        .map(|i| i as u8)
        .ok_or_else(|| format!("Unknown color `{}`. Use {}", name.chars().take(40).collect::<String>(), COLORS.join(", ")))
}

/// Checks the name of a set, an action or a layer comp.
pub fn check_name(name: &str) -> Result<String, String> {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err("The name is empty".into());
    }
    if clean.chars().count() > MAX_NAME {
        return Err(format!("The name is longer than {MAX_NAME} characters"));
    }
    Ok(clean.to_string())
}

pub fn action_json(set: Option<&str>, a: &Action) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), json!(a.name));
    if let Some(s) = set {
        m.insert("set".into(), json!(s));
    }
    if let Some(k) = a.key {
        m.insert("functionKey".into(), json!(k.to_string()));
    }
    if a.color != 0 {
        m.insert("color".into(), json!(COLORS[a.color as usize % COLORS.len()]));
    }
    m.insert("steps".into(), steps_json(&a.steps));
    Value::Object(m)
}

/// The library as an array of actions. The set is an attribute of each action, so an older
/// version of the program can read the file. A set without actions is not in the file.
pub fn library_to_array(lib: &Library) -> Value {
    Value::Array(lib.iter().map(|(_, s, a)| action_json(Some(&s.name), a)).collect())
}

/// The complete library with empty sets, for the application settings.
pub fn library_to_sets(lib: &Library) -> Value {
    let sets: Vec<Value> =
        lib.sets.iter().map(|s| json!({"name": s.name, "actions": s.actions.iter().map(|a| action_json(None, a)).collect::<Vec<_>>()})).collect();
    json!({"sets": sets})
}

/// Reads actions from JSON. The accepted forms are: an array of actions, an array of steps (the
/// form of the CLI), one action, one set with `actions`, and an object with `sets`.
pub fn library_from_json(v: &Value, fallback: &str) -> Result<Library, String> {
    let mut r = Reader { steps: 0 };
    let mut lib = Library::default();
    let add = |lib: &mut Library, set: &str, a: Action| -> Result<(), String> {
        let at = match lib.sets.iter().position(|s| s.name == set) {
            Some(i) => i,
            None => {
                lib.sets.push(ActionSet { name: check_name(set)?, actions: Vec::new() });
                lib.sets.len() - 1
            }
        };
        lib.sets[at].actions.push(a);
        if lib.len() > MAX_ACTIONS { Err(format!("More than {MAX_ACTIONS} actions")) } else { Ok(()) }
    };
    match v {
        Value::Array(a) if a.first().is_some_and(|f| f.get("id").is_some()) => {
            let steps = r.list(Some(v), "steps", 0)?;
            add(&mut lib, fallback, Action { name: check_name(fallback)?, steps, ..Action::default() })?;
        }
        Value::Array(a) => {
            for (i, item) in a.iter().enumerate() {
                let set = item.get("set").and_then(|s| s.as_str()).unwrap_or(fallback);
                let action = r.action(item).map_err(|e| format!("Entry {}: {e}", i + 1))?;
                add(&mut lib, set, action)?;
            }
        }
        Value::Object(o) if o.contains_key("sets") => {
            let sets = o["sets"].as_array().ok_or("`sets` must be a list")?;
            if sets.len() > MAX_ACTIONS {
                return Err(format!("More than {MAX_ACTIONS} sets"));
            }
            for s in sets {
                let name = check_name(s.get("name").and_then(|v| v.as_str()).ok_or("A set needs a `name`")?)?;
                let mut set = ActionSet { name, actions: Vec::new() };
                for a in s.get("actions").and_then(|v| v.as_array()).map_or(&[][..], |a| a) {
                    set.actions.push(r.action(a)?);
                }
                lib.sets.push(set);
                if lib.len() > MAX_ACTIONS {
                    return Err(format!("More than {MAX_ACTIONS} actions"));
                }
            }
        }
        Value::Object(o) if o.contains_key("actions") => {
            let set = o.get("name").and_then(|v| v.as_str()).unwrap_or(fallback);
            for a in o["actions"].as_array().ok_or("`actions` must be a list")? {
                add(&mut lib, set, r.action(a)?)?;
            }
        }
        Value::Object(o) if o.contains_key("steps") => add(&mut lib, fallback, r.action(v)?)?,
        _ => return Err("The file has no actions. Expected a list of actions or a list of steps.".into()),
    }
    Ok(lib)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested() -> Steps {
        let inner = Step::from_parts(ID_LOOP, &json!({"count": 3, "steps": [{"id": "filter.sharpen.sharpen"}]})).unwrap();
        let mut stop = Step::from_parts(ID_STOP, &json!({"message": "Look", "allowContinue": false})).unwrap();
        stop.enabled = false;
        let cond = Step::new(StepKind::If {
            condition: "doc.width > doc.height".into(),
            then: Arc::new(vec![Step::command("image.autoTone", json!({})), inner]),
            otherwise: Arc::new(vec![stop]),
        });
        let mut blur = Step::command("filter.blur.gaussianBlur", json!({"radius": {"expr": "doc.width / 100"}}));
        blur.dialog = true;
        let path = Step::from_parts(ID_PATH, &json!({"name": "P", "closed": true, "nodes": [[1, 2], [3, 4, 1, 1, -1, -1]]})).unwrap();
        let event = Step::from_parts(ID_EVENT, &json!({"event": "Set", "code": "setd", "descriptor": "00ff10"})).unwrap();
        Arc::new(vec![blur, cond, path, event])
    }

    #[test]
    fn json_keeps_all_step_kinds() {
        let mut lib = Library::default();
        let mut a = Action::new("Première", nested().to_vec());
        a.key = Some(FunctionKey::parse("shift+F5").unwrap());
        a.color = 4;
        lib.sets.push(ActionSet { name: "Mine".into(), actions: vec![a, Action::new("Empty", vec![])] });
        lib.sets
            .push(ActionSet { name: "Other".into(), actions: vec![Action::new("X", vec![Step::command("image.trim", json!({"a": [1, null]}))])] });
        let array = library_to_array(&lib);
        assert_eq!(library_from_json(&array, "f").unwrap(), lib);
        lib.sets.push(ActionSet { name: "No actions".into(), actions: vec![] });
        assert_eq!(library_from_json(&library_to_sets(&lib), "f").unwrap(), lib);
        // The first version of the format reads the same file.
        let old: Vec<crate::session::NamedAction> = serde_json::from_value(array).unwrap();
        assert_eq!(old.len(), 3);
        assert_eq!(old[0].steps[1].id, ID_IF);
        assert!(old[0].steps[1].enabled);
    }

    #[test]
    fn old_files_and_step_lists_are_readable() {
        let old =
            json!([{"name": "A", "steps": [{"id": "image.trim", "params": {}}, {"id": "image.autoTone", "params": {"x": 1}, "enabled": false}]}]);
        let lib = library_from_json(&old, "Imported").unwrap();
        assert_eq!((lib.sets[0].name.as_str(), lib.sets[0].actions[0].name.as_str()), ("Imported", "A"));
        assert!(!lib.sets[0].actions[0].steps[1].enabled);
        let flat = json!([{"id": "image.trim"}, {"id": "image.autoTone"}]);
        assert_eq!(library_from_json(&flat, "Web").unwrap().sets[0].actions[0].steps.len(), 2);
        assert_eq!(library_from_json(&json!({"name": "S", "actions": [{"name": "A", "steps": []}]}), "f").unwrap().sets[0].name, "S");
        assert_eq!(library_from_json(&json!({"name": "S", "steps": [{"id": "image.trim"}]}), "f").unwrap().sets[0].actions[0].name, "S");
        for (bad, part) in [
            (json!(5), "no actions"),
            (json!([{"steps": []}]), "needs a `name`"),
            (json!([{"name": "", "steps": []}]), "empty"),
            (json!([{"name": "A", "steps": [{"params": {}}]}]), "step 1: A step needs an `id`"),
            (json!([{"name": "A", "steps": [{"id": "x", "params": 4}]}]), "`params` must be an object"),
            (json!([{"name": "A", "steps": 4}]), "list of steps"),
            (json!([{"name": "A", "steps": [{"id": ID_IF, "params": {"condition": "1 +"}}]}]), "a value"),
            (json!([{"name": "A", "steps": [{"id": ID_LOOP, "params": {}}]}]), "`count` or `while`"),
            (json!([{"name": "A", "steps": [{"id": ID_LOOP, "params": {"count": 1, "max": 0}}]}]), "`max`"),
            (json!([{"name": "A", "steps": [], "functionKey": "F99"}]), "function key"),
            (json!([{"name": "A", "steps": [], "color": "pink"}]), "Unknown color"),
            (json!([{"name": "A", "steps": [{"id": ID_PATH, "params": {"nodes": [[1]]}}]}]), "point"),
            (json!([{"name": "A", "steps": [{"id": ID_EVENT, "params": {"code": "x", "descriptor": "0"}}]}]), "hexadecimal"),
        ] {
            let e = library_from_json(&bad, "f").expect_err(&bad.to_string());
            assert!(e.contains(part), "{bad} gives {e}");
        }
        let mut deep = json!({"id": "image.trim"});
        for _ in 0..40 {
            deep = json!({"id": ID_LOOP, "params": {"count": 1, "steps": [deep]}});
        }
        assert!(library_from_json(&json!([deep]), "f").unwrap_err().contains("levels"));
    }

    #[test]
    fn addresses_find_nested_steps() {
        let mut steps = nested();
        let at = |s: &str| StepPath::parse(&json!(s)).unwrap();
        assert_eq!(step_at(&steps, &at("1.0.1.0.0")).unwrap().id(), "filter.sharpen.sharpen");
        assert_eq!(step_at(&steps, &at("1.1.0")).unwrap().id(), ID_STOP);
        assert!(step_at(&steps, &at("1.1.1")).is_none());
        assert!(step_at(&steps, &at("0.0.0")).is_none(), "a command has no branch");
        assert!(list_at(&steps, &at("1.1.1")).is_some(), "the end of a list is an address for a new step");
        assert!(list_at(&steps, &at("1.1.2")).is_none());
        assert_eq!(StepPath::parse(&json!([1, 0, 1, 0, 0])).unwrap(), at("1.0.1.0.0"));
        assert_eq!(StepPath::parse(&json!(2)).unwrap().0, [2]);
        assert_eq!((at("1.0.1.0.0").label(), at("1.1.0").label()), ("2.2.1".into(), "2.else.1".into()));
        for bad in [json!("1.0"), json!(-1), json!("x"), json!([1, 2]), json!(1.5), json!({}), json!([1, 0, 1e9])] {
            assert!(StepPath::parse(&bad).is_err(), "{bad}");
        }
        let before = steps.clone();
        let (list, i) = list_at_mut(&mut steps, &at("1.0.1.0.0")).unwrap();
        list.remove(i);
        assert_eq!(count_steps(&steps) + 1, count_steps(&before));
        assert_eq!(count_steps(&before), 8);
        assert_eq!(nesting(&before), 3);
        let r = rows(&before);
        assert_eq!(r.len(), 8);
        assert_eq!(r.iter().map(|r| r.path.to_string()).collect::<Vec<_>>(), ["0", "1", "1.0.0", "1.0.1", "1.0.1.0.0", "1.1.0", "2", "3"]);
        assert_eq!(r.iter().map(|r| r.depth).collect::<Vec<_>>(), [0, 0, 1, 1, 2, 1, 0, 0]);
        assert!(r[5].in_else && !r[3].in_else);
    }

    #[test]
    fn function_keys_have_one_text_form() {
        assert_eq!(FunctionKey::parse("ctrl + shift + f12").unwrap().to_string(), "Shift+Ctrl+F12");
        assert_eq!(FunctionKey::parse("Cmd+F1").unwrap(), FunctionKey { number: 1, shift: false, command: true });
        for bad in ["", "F0", "F16", "F", "A", "F1+F2", "Shift", "F1x", "F300"] {
            assert!(FunctionKey::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_library_finds_actions_by_name_and_position() {
        let set = |n: &str, a: &[&str]| ActionSet { name: n.into(), actions: a.iter().map(|n| Action::new(*n, vec![])).collect() };
        let lib = Library { sets: vec![set("One", &["a", "b"]), set("Empty", &[]), set("Two", &["A", "c"])] };
        assert_eq!(lib.find(None, "a"), Some(ActionRef { set: 0, action: 0 }));
        assert_eq!(lib.find(None, "A"), Some(ActionRef { set: 2, action: 0 }), "an exact name wins");
        assert_eq!(lib.find(Some("two"), "a"), Some(ActionRef { set: 2, action: 0 }));
        assert_eq!(lib.find(Some("one"), "c"), None);
        for i in 0..4 {
            assert_eq!(lib.flat_index(lib.from_flat(i).unwrap()), i);
        }
        assert_eq!(lib.from_flat(2), Some(ActionRef { set: 2, action: 0 }));
        assert_eq!(lib.from_flat(4), None);
    }
}
