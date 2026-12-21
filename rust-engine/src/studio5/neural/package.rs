//! Model packages (`.rcmodel`): a ZIP archive with the description in `model.json` and the
//! weights in the `safetensors` format.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};

use super::graph::Graph;
use super::safetensors::{self, DataType};
use super::sha256;
use super::tensor::Shape;
use crate::studio5::zip;

pub const VERSION: u64 = 1;
pub const WEIGHTS_FILE: &str = "weights.safetensors";
/// The largest enlargement of one model.
const MAX_SCALE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    SuperResolution,
    Denoise,
    JpegCleanup,
    /// The result is a mask, for example of the main subject.
    Segmentation,
    /// Another network that gives an image.
    Restore,
}

impl Task {
    pub const ALL: [Task; 5] = [Task::SuperResolution, Task::Denoise, Task::JpegCleanup, Task::Segmentation, Task::Restore];

    pub fn name(self) -> &'static str {
        match self {
            Task::SuperResolution => "superResolution",
            Task::Denoise => "denoise",
            Task::JpegCleanup => "jpegCleanup",
            Task::Segmentation => "segmentation",
            Task::Restore => "restore",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Image,
    /// The network gives the difference to its input.
    Residual,
    /// One channel from 0 to 1.
    Mask,
}

#[derive(Clone, Debug)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub license: String,
    pub task: Task,
    pub scale: usize,
    /// The last input channel is the noise level (standard deviation divided by 255).
    pub noise_level: bool,
    /// The input values for black and white.
    pub range: [f32; 2],
    /// The network works with linear light and not with sRGB values.
    pub linear: bool,
    pub output: OutputKind,
    /// The overlap of tiles for a network that reads the complete image.
    pub overlap: Option<usize>,
    pub graph: Graph,
    /// The checksum of the weights file.
    pub checksum: String,
    /// "built-in" or the path of the file.
    pub source: String,
}

fn text(info: &Value, key: &str, max: usize) -> Result<String, String> {
    match &info[key] {
        Value::Null => Ok(String::new()),
        Value::String(s) if s.len() <= max => Ok(s.clone()),
        Value::String(_) => Err(format!("The text \"{key}\" in model.json is longer than {max} bytes")),
        _ => Err(format!("\"{key}\" in model.json must be text")),
    }
}

fn one_of<T: Copy>(info: &Value, key: &str, default: Option<T>, options: &[(&str, T)]) -> Result<T, String> {
    let names = || options.iter().map(|o| o.0).collect::<Vec<_>>().join(", ");
    match (&info[key], default) {
        (Value::Null, Some(v)) => Ok(v),
        (Value::String(s), _) if options.iter().any(|o| o.0 == s) => Ok(options.iter().find(|o| o.0 == s).map(|o| o.1).unwrap_or(options[0].1)),
        _ => Err(format!("\"{key}\" in model.json must be one of: {}", names())),
    }
}

impl Model {
    /// Reads and checks a package. The network gets a test of all shapes, so a run can only
    /// fail because of the image size.
    pub fn read(bytes: &[u8], source: &str) -> Result<Model, String> {
        let files = zip::read(bytes).map_err(|e| format!("This is not a model package: {e}"))?;
        let find = |name: &str| {
            let file = files.iter().find(|f| f.name == name);
            file.map(|f| f.data.as_slice()).ok_or_else(|| format!("The model package has no file \"{name}\""))
        };
        let info: Value = serde_json::from_slice(find("model.json")?).map_err(|e| format!("model.json is not correct JSON: {e}"))?;
        if info["format"] != "rcmodel" {
            return Err("model.json does not have the format \"rcmodel\"".into());
        }
        if info["version"].as_u64() != Some(VERSION) {
            return Err(format!("The model package has the version {}. This program reads version {VERSION}", info["version"]));
        }
        let id = text(&info, "id", 64)?;
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            return Err("\"id\" in model.json must have 1 to 64 letters, digits, dots, hyphens or underscores".into());
        }
        let task = one_of(&info, "task", None, &Task::ALL.map(|t| (t.name(), t)))?;
        let scale = match &info["scale"] {
            Value::Null => 1,
            v => v.as_u64().filter(|n| (1..=MAX_SCALE as u64).contains(n)).ok_or("\"scale\" in model.json must be from 1 to 8")? as usize,
        };
        let input = &info["input"];
        one_of(input, "channels", Some(()), &[("rgb", ())])?;
        let linear = one_of(input, "colorSpace", Some(false), &[("srgb", false), ("linear", true)])?;
        let noise_level = match &input["noiseLevel"] {
            Value::Null => false,
            v => v.as_bool().ok_or("\"noiseLevel\" in model.json must be true or false")?,
        };
        let range = match &input["range"] {
            Value::Null => [0.0, 1.0],
            v => {
                let list: Option<Vec<f32>> = v.as_array().and_then(|l| l.iter().map(|n| n.as_f64().map(|n| n as f32)).collect());
                match list.as_deref() {
                    Some(&[a, b]) if a.is_finite() && b.is_finite() && a.abs() <= 1e4 && b.abs() <= 1e4 && b - a >= 1e-3 => [a, b],
                    _ => return Err("\"range\" in model.json must have the values for black and white, for example [0, 1]".into()),
                }
            }
        };
        let kinds = [("image", OutputKind::Image), ("residual", OutputKind::Residual), ("mask", OutputKind::Mask)];
        let output = one_of(&info, "output", Some(OutputKind::Image), &kinds)?;
        if (output == OutputKind::Mask) != (task == Task::Segmentation) {
            return Err("A segmentation model must have the output \"mask\", and other models must not have it".into());
        }
        if scale != 1 && (task != Task::SuperResolution || output != OutputKind::Image) {
            return Err("Only a superResolution model with the output \"image\" can have a scale that is not 1".into());
        }
        let overlap = match &info["overlap"] {
            Value::Null => None,
            v => Some(v.as_u64().filter(|n| *n <= 4096).ok_or("\"overlap\" in model.json must be from 0 to 4096")? as usize),
        };
        let file = match &info["weights"]["file"] {
            Value::Null => WEIGHTS_FILE,
            v => v.as_str().ok_or("The name of the weights file in model.json must be text")?,
        };
        let data = find(file)?;
        let checksum = sha256::hex_digest(data);
        let expected = info["weights"]["sha256"].as_str().ok_or("model.json has no checksum (\"weights\": {\"sha256\": …})")?;
        if !expected.eq_ignore_ascii_case(&checksum) {
            return Err("The weights are damaged: the checksum does not agree with model.json".into());
        }
        let weights = safetensors::read(data)?.weights;
        if let Some((name, _)) = weights.iter().find(|(_, w)| w.data.iter().any(|v| !v.is_finite())) {
            return Err(format!("The tensor \"{name}\" has values that are not finite numbers"));
        }
        let graph = Graph::from_json(&info["graph"], &weights)?;
        let channels = 3 + noise_level as usize;
        if graph.input_channels != channels {
            return Err(format!("The network has {} input channels, but model.json describes {channels}", graph.input_channels));
        }
        let test = graph.multiple()?.map(|m| 64usize.next_multiple_of(m.max(1)));
        let shape = graph.plan(Shape::new(1, channels, test[0], test[1]))?.output(&graph);
        let results = if output == OutputKind::Mask { 1 } else { 3 };
        if shape.c != results {
            return Err(format!("The network has {} output channels, but this task needs {results}", shape.c));
        }
        if graph.scale().iter().any(|r| r.num != r.den * scale) || [shape.h, shape.w] != test.map(|v| v * scale) {
            return Err(format!("The size of the result does not agree with the scale {scale} in model.json"));
        }
        let name = text(&info, "name", 200)?;
        Ok(Model {
            name: if name.is_empty() { id.clone() } else { name },
            id,
            description: text(&info, "description", 4000)?,
            author: text(&info, "author", 200)?,
            license: text(&info, "license", 20_000)?,
            task,
            scale,
            noise_level,
            range,
            linear,
            output,
            overlap,
            graph,
            checksum,
            source: source.to_string(),
        })
    }

    /// The facts for a list of models.
    pub fn describe(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "task": self.task.name(),
            "scale": self.scale,
            "noiseLevel": self.noise_level,
            "parameters": self.graph.param_count(),
            "layers": self.graph.nodes.len(),
            "description": self.description,
            "author": self.author,
            "license": self.license,
            "sha256": self.checksum,
            "source": self.source,
        })
    }
}

/// Makes a package. `info` is the content of `model.json` without the entry `weights`.
pub fn write(info: &Value, tensors: &[(&str, &[usize], &[f32])], kind: DataType) -> Result<Vec<u8>, String> {
    let weights = safetensors::write(tensors, kind, &BTreeMap::new())?;
    let mut info = info.clone();
    let map = info.as_object_mut().ok_or("The description of a model must be an object")?;
    map.insert("weights".into(), json!({"file": WEIGHTS_FILE, "sha256": sha256::hex_digest(&weights)}));
    let info = serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?;
    zip::write(&[("model.json", &info, false), (WEIGHTS_FILE, &weights, false)])
}

/// The packages in the program. `tools/train_models` makes them.
const FILES: &[&[u8]] = &[include_bytes!("../../../assets/models/superres2x.rcmodel")];

/// The models that are part of the program.
pub fn built_in() -> &'static [Arc<Model>] {
    static MODELS: LazyLock<Vec<Arc<Model>>> =
        LazyLock::new(|| FILES.iter().filter_map(|b| Model::read(b, "built-in").ok()).map(Arc::new).collect());
    &MODELS
}
