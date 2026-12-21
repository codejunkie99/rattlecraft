//! Several filters as one step: the pipeline behind the Filter Gallery dialog.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::edit::edit_active;
use crate::studio5::filters;
use crate::studio5::filters::registry::{FilterContext, FilterSpec, Values};
use crate::studio5::params::Params;

/// One effect layer of the gallery dialog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StackEntry {
    /// The id of a filter in the registry.
    pub id: String,
    /// The parameters of the filter. A missing key gives the default value. The key `seed`
    /// gives this entry its own noise.
    #[serde(default)]
    pub values: Map<String, Value>,
    #[serde(default = "yes")]
    pub visible: bool,
}

fn yes() -> bool {
    true
}

impl StackEntry {
    pub fn new(id: impl Into<String>) -> Self {
        StackEntry { id: id.into(), values: Map::new(), visible: true }
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.values.insert(key.into(), value.into());
        self
    }

    /// Finds the filter and checks all values.
    fn resolve(&self) -> Result<(&'static FilterSpec, Values), String> {
        let spec = filters::find(&self.id).ok_or_else(|| format!("Unknown filter: {}", self.id))?;
        for key in self.values.keys() {
            if key != "seed" && !spec.params.iter().any(|p| p.key == key) {
                return Err(format!("{}: the filter has no parameter `{key}`", self.id));
            }
        }
        // `Value` needs an object, so the map moves into one for the check.
        let values = Values::from_json(spec.params, &Value::Object(self.values.clone())).map_err(|e| format!("{}: {e}", self.id))?;
        Ok((spec, values))
    }

    fn seed(&self, default: u32) -> Result<u32, String> {
        match self.values.get("seed").filter(|v| !v.is_null()) {
            None => Ok(default),
            Some(v) => v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| format!("{}: `seed` must be a whole number from 0 to {}", self.id, u32::MAX)),
        }
    }
}

/// The filters of the gallery in the order in which they run: the first entry changes the
/// image first. The dialog shows the last entry at the top of its list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GalleryStack {
    pub entries: Vec<StackEntry>,
}

/// The largest number of entries. It limits the time that one command can take.
pub const MAX_ENTRIES: usize = 32;

impl GalleryStack {
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let stack: GalleryStack = GalleryStack::deserialize(v).map_err(|e| format!("The filter list is not valid: {e}"))?;
        stack.check()?;
        Ok(stack)
    }

    pub fn to_json(&self) -> Value {
        json!(self)
    }

    /// Checks all entries, also the hidden ones, without a change to an image.
    pub fn check(&self) -> Result<(), String> {
        if self.entries.len() > MAX_ENTRIES {
            return Err(format!("The filter list has {} entries. The limit is {MAX_ENTRIES}", self.entries.len()));
        }
        self.entries.iter().try_for_each(|e| {
            e.resolve()?;
            e.seed(0).map(|_| ())
        })
    }

    /// Runs the visible entries. An empty stack gives a copy of the image.
    pub fn render(&self, surface: &Surface, cx: &FilterContext) -> Result<Surface, String> {
        self.render_scaled(surface, cx, 1.0)
    }

    /// Runs the visible entries on a preview image that is `scale` times the original size.
    pub fn render_scaled(&self, surface: &Surface, cx: &FilterContext, scale: f32) -> Result<Surface, String> {
        self.check()?;
        let mut image = None;
        for e in self.entries.iter().filter(|e| e.visible) {
            let (spec, values) = e.resolve()?;
            let values = if scale == 1.0 { values } else { values.scaled(scale) };
            let cx = FilterContext { seed: e.seed(cx.seed)?, ..*cx };
            image = Some((spec.run)(image.as_ref().unwrap_or(surface), &values, &cx).map_err(|m| format!("{}: {m}", e.id))?);
        }
        Ok(image.unwrap_or_else(|| surface.clone_surface()))
    }
}

/// The catalog entry for [`run_command`].
pub const COMMAND: CommandSpec = CommandSpec {
    id: "filter.filterGallery",
    label: "Filter Gallery…",
    menu: "Filter",
    shortcut: None,
    description: "Apply a list of gallery filters to the active layer as one step",
};

/// Runs `filter.filterGallery`: applies `entries` to the active layer in one undo step.
///
/// Parameters: `entries` (list of `{id, values, visible}`), `seed` (whole number, default 1),
/// and for the texture `Loaded` one of `textureLayer` (layer id) and `texturePath` (image file).
pub fn run_command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let entries = p.get("entries").ok_or("Missing `entries`: a list of {id, values, visible}")?;
    let stack = GalleryStack::from_json(&json!({ "entries": entries }))?;
    let applied: Vec<&str> = stack.entries.iter().filter(|e| e.visible).map(|e| e.id.as_str()).collect();
    if applied.is_empty() {
        return Err("`entries` has no visible filter".into());
    }
    let seed = p.u32("seed", 1, 0..=u32::MAX)?;
    let map = texture_source(session, &p)?;
    let (foreground, background) = (session.foreground, session.background);
    let mut size = (0, 0);
    edit_active(session, "Filter Gallery", |s| {
        let out = stack.render(s, &FilterContext { foreground, background, seed, map: map.as_ref() })?;
        size = (out.w, out.h);
        Ok(out)
    })?;
    Ok(json!({"ok": true, "applied": applied, "count": applied.len(), "width": size.0, "height": size.1}))
}

/// Reads the texture image from a layer or from a file.
fn texture_source(session: &StudioSession, p: &Params) -> Result<Option<Surface>, String> {
    match (p.get("textureLayer"), p.str("texturePath")?) {
        (Some(_), Some(_)) => Err("Give only one of `textureLayer` and `texturePath`".into()),
        (Some(_), None) => {
            let id = p.u32("textureLayer", 0, 0..=u32::MAX)?;
            let layer = session.doc.layers.iter().find(|l| l.id == id).ok_or_else(|| format!("`textureLayer`: the document has no layer with the id {id}"))?;
            if !layer.has_pixels {
                return Err(format!("`textureLayer`: the layer {id} has no pixels"));
            }
            Ok(Some(layer.pixels.clone_surface()))
        }
        (None, Some(path)) => {
            let bytes = session.io.read(path)?;
            let doc = crate::codecs_io::open_document_bytes(&bytes, path)?;
            Ok(Some(crate::rt_core::compose::composite_document(&doc)))
        }
        (None, None) => Ok(None),
    }
}
