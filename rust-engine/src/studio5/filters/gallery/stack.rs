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
            Some(v) => v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("{}: `seed` must be a whole number from 0 to {}", self.id, u32::MAX)),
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
        let out = stack.render(s, &FilterContext { foreground, background, seed, map: map.as_ref(), ..Default::default() })?;
        size = (out.w, out.h);
        Ok(out)
    })?;
    Ok(json!({"ok": true, "applied": applied, "count": applied.len(), "width": size.0, "height": size.1}))
}

/// Reads the texture image from a layer or from a file: the parameters `textureLayer` and
/// `texturePath`. The result is `None` when both are missing.
pub(in crate::studio5::filters) fn texture_source(session: &StudioSession, p: &Params) -> Result<Option<Surface>, String> {
    match (p.get("textureLayer"), p.str("texturePath")?) {
        (Some(_), Some(_)) => Err("Give only one of `textureLayer` and `texturePath`".into()),
        (Some(_), None) => {
            let id = p.u32("textureLayer", 0, 0..=u32::MAX)?;
            let layer = session
                .doc
                .layers
                .iter()
                .find(|l| l.id == id)
                .ok_or_else(|| format!("`textureLayer`: the document has no layer with the id {id}"))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn image() -> Surface {
        let mut s = Surface::new(48, 36, Rgba8::new(40, 90, 160, 255));
        for y in 8..28 {
            for x in 10..38 {
                s.set_pixel(x, y, Rgba8::new(220, (x * 5) as u8, (y * 6) as u8, 255));
            }
        }
        s
    }

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("gallery", 48, 36, Rgba8::white());
        let i = s.active_layer_idx();
        s.doc.layers[i].pixels = image();
        s.dirty = false;
        s
    }

    fn pixels(s: &StudioSession) -> Vec<u8> {
        s.doc.layers[s.active_layer_idx()].pixels.data.clone()
    }

    fn two() -> GalleryStack {
        GalleryStack {
            entries: vec![
                StackEntry::new("filter.artistic.cutout").with("numberOfLevels", 5),
                StackEntry::new("filter.texture.texturizer").with("texture", "Burlap").with("relief", 12),
            ],
        }
    }

    #[test]
    fn a_stack_survives_json() {
        let mut stack = two();
        stack.entries[1].visible = false;
        assert_eq!(GalleryStack::from_json(&stack.to_json()).unwrap(), stack);
        let short = GalleryStack::from_json(&json!({"entries": [{"id": "filter.sketch.stamp"}]})).unwrap();
        assert_eq!(short.entries[0], StackEntry::new("filter.sketch.stamp"), "values and visible are optional");
    }

    #[test]
    fn the_entries_run_in_their_order() {
        let (s, cx) = (image(), FilterContext::default());
        let stack = two();
        let one = |e: &StackEntry, s: &Surface| GalleryStack { entries: vec![e.clone()] }.render(s, &cx).unwrap();
        let by_hand = one(&stack.entries[1], &one(&stack.entries[0], &s));
        assert!(stack.render(&s, &cx).unwrap().data == by_hand.data);
        let turned = GalleryStack { entries: vec![stack.entries[1].clone(), stack.entries[0].clone()] };
        assert!(turned.render(&s, &cx).unwrap().data != by_hand.data);
    }

    #[test]
    fn hidden_entries_do_not_run() {
        let (s, cx) = (image(), FilterContext::default());
        let mut stack = two();
        stack.entries[0].visible = false;
        let only = GalleryStack { entries: vec![stack.entries[1].clone()] };
        assert!(stack.render(&s, &cx).unwrap().data == only.render(&s, &cx).unwrap().data);
        stack.entries[1].visible = false;
        assert!(stack.render(&s, &cx).unwrap().data == s.data);
        assert!(GalleryStack::default().render(&s, &cx).unwrap().data == s.data);
    }

    #[test]
    fn an_entry_can_have_its_own_seed() {
        let (s, cx) = (image(), FilterContext::default());
        let grain = |seed: Option<u32>| {
            let mut e = StackEntry::new("filter.texture.grain");
            if let Some(n) = seed {
                e = e.with("seed", n);
            }
            GalleryStack { entries: vec![e] }.render(&s, &cx).unwrap().data
        };
        assert!(grain(None) == grain(Some(1)) && grain(None) != grain(Some(2)));
    }

    #[test]
    fn wrong_stacks_give_an_error_that_names_the_problem() {
        for (entries, part) in [
            (json!([{"id": "filter.nothing"}]), "filter.nothing"),
            (json!([{"id": "filter.sketch.stamp", "values": {"size": 3}}]), "`size`"),
            (json!([{"id": "filter.sketch.stamp", "values": {"smoothness": 5000}}]), "smoothness"),
            (json!([{"id": "filter.sketch.stamp", "values": {"seed": -1}}]), "seed"),
            (json!([{"id": "filter.sketch.stamp", "visble": true}]), "visble"),
            (json!([{"values": {}}]), "id"),
            (json!("filter.sketch.stamp"), "not valid"),
            (json!(vec![json!({"id": "filter.sketch.stamp"}); MAX_ENTRIES + 1]), "limit"),
            // A hidden entry must be correct too.
            (json!([{"id": "filter.nothing", "visible": false}]), "filter.nothing"),
        ] {
            let e = GalleryStack::from_json(&json!({"entries": entries})).unwrap_err();
            assert!(e.contains(part), "{e}");
        }
    }

    #[test]
    fn the_command_is_one_undo_step() {
        let mut s = session();
        let before = pixels(&s);
        let r = run_command(&mut s, &json!({"entries": two().to_json()["entries"]})).unwrap();
        assert_eq!((r["count"].as_u64(), r["width"].as_u64(), r["height"].as_u64()), (Some(2), Some(48), Some(36)));
        assert_eq!(r["applied"][1], "filter.texture.texturizer");
        let want =
            two().render(&image(), &FilterContext { foreground: s.foreground, background: s.background, seed: 1, ..Default::default() }).unwrap();
        assert!(pixels(&s) == want.data && s.dirty);
        s.dispatch("edit.undo", &json!({})).unwrap();
        assert!(pixels(&s) == before, "one undo gives the original image");
    }

    #[test]
    fn a_command_that_fails_changes_nothing() {
        for bad in [
            json!({}),
            json!({"entries": []}),
            json!({"entries": [{"id": "filter.sketch.stamp", "visible": false}]}),
            json!({"entries": [{"id": "filter.sketch.stamp"}, {"id": "filter.texture.texturizer", "values": {"texture": "Loaded"}}]}),
            json!({"entries": [{"id": "filter.sketch.stamp"}], "textureLayer": 99999}),
            json!({"entries": [{"id": "filter.sketch.stamp"}], "texturePath": "no-such-file.png"}),
            json!({"entries": [{"id": "filter.sketch.stamp"}], "seed": -4}),
        ] {
            let mut s = session();
            let before = pixels(&s);
            assert!(run_command(&mut s, &bad).is_err(), "{bad}");
            assert!(pixels(&s) == before && !s.dirty, "{bad}");
        }
        let mut s = session();
        let i = s.active_layer_idx();
        s.doc.layers[i].flags.locked_pixels = true;
        let before = pixels(&s);
        assert!(run_command(&mut s, &json!({"entries": [{"id": "filter.sketch.stamp"}]})).unwrap_err().contains("locked"));
        assert!(pixels(&s) == before && !s.dirty);
    }

    #[test]
    fn the_command_respects_the_selection_and_uses_a_texture_layer() {
        let mut s = session();
        let id = s.doc.layers[s.active_layer_idx()].id;
        let before = pixels(&s);
        s.doc.has_selection = true;
        s.doc.selection = crate::rt_core::raster::Mask8::new(48, 36, 0);
        for y in 0..36 {
            for x in 0..24 {
                s.doc.selection.set(x, y, 255);
            }
        }
        // The layer is its own texture here.
        let p = json!({"entries": [{"id": "filter.texture.texturizer", "values": {"texture": "Loaded", "relief": 40}}, {"id": "filter.plugin.duotone"}], "textureLayer": id});
        run_command(&mut s, &p).unwrap();
        let after = pixels(&s);
        for i in 0..48 * 36 {
            let same = before[i * 4..i * 4 + 4] == after[i * 4..i * 4 + 4];
            assert!(same || i % 48 < 24, "pixel {i} is not selected");
        }
        assert!(before != after);
    }

    #[test]
    fn a_preview_with_half_size_looks_like_the_full_result() {
        // The preview must have the same tones as the final image, only with less detail.
        let big = {
            let mut s = Surface::new(240, 180, Rgba8::new(40, 90, 160, 255));
            for y in 40..140 {
                for x in 50..190 {
                    s.set_pixel(x, y, Rgba8::new(220, x as u8, y as u8, 255));
                }
            }
            s
        };
        let cx = FilterContext::default();
        let stack = GalleryStack { entries: vec![StackEntry::new("filter.artistic.paletteKnife"), StackEntry::new("filter.plugin.duotone")] };
        let full = stack.render(&big, &cx).unwrap().resample_bilinear(120, 90);
        let half = big.resample_bilinear(120, 90);
        let error = |s: Surface| full.data.iter().zip(&s.data).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / full.data.len() as f64;
        let scaled = error(stack.render_scaled(&half, &cx, 0.5).unwrap());
        let wrong = error(stack.render(&half, &cx).unwrap());
        assert!(scaled < 12.0 && scaled < wrong, "with the scale {scaled}, without it {wrong}");
    }
}
