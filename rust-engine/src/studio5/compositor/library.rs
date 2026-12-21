//! The layer styles that the user saved, and the style files of Photoshop (`.asl`).

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::options::BlendOptions;
use super::style::{EffectFill, LayerStyle};
use crate::studio5::descriptor::{Descriptor, Item};
use crate::studio5::psd::bytes::Reader;
use crate::studio5::psd::effects::{self, Light};
use crate::studio5::psd::pattern::{self, Patterns};

/// Most styles that one file can add.
const MAX_STYLES: usize = 4096;

#[derive(Clone, Serialize, Deserialize)]
pub struct UserStyle {
    pub name: String,
    pub style: LayerStyle,
    #[serde(default)]
    pub options: BlendOptions,
}

/// Adds styles. A style with the same name is replaced.
pub fn add(list: &mut Arc<Vec<UserStyle>>, new: Vec<UserStyle>) {
    let list = Arc::make_mut(list);
    for s in new {
        match list.iter_mut().find(|o| o.name == s.name) {
            Some(o) => *o = s,
            None => list.push(s),
        }
    }
}

/// Writes a style file. The format has no place for the blending options.
pub fn write_asl(list: &[UserStyle]) -> Vec<u8> {
    let mut patterns = Patterns { list: Vec::new(), known: 0 };
    let mut body = Vec::new();
    for s in list {
        let st = &s.style;
        let kinds = |k: fn(&EffectFill) -> bool| st.overlays.iter().filter(|o| k(&o.fill)).count();
        // Older programs read only the form with one effect of each kind.
        let multi = st.drop_shadows.len().max(st.inner_shadows.len()).max(st.strokes.len()) > 1
            || kinds(|f| matches!(f, EffectFill::Color(_))) > 1
            || kinds(|f| matches!(f, EffectFill::Gradient(_))) > 1
            || kinds(|f| matches!(f, EffectFill::Pattern(_))) > 1;
        let id = pattern::unique_id(s.name.as_bytes(), 0x0041_534C);
        let mut one = Vec::new();
        Descriptor::new("null").with("Nm  ", Item::Text(s.name.clone())).with("Idnt", Item::Text(id)).write_versioned(&mut one);
        let fx = effects::to_descriptor(st, multi, &mut patterns);
        Descriptor::new("Styl").with("Lefx", Item::Descriptor(fx)).write_versioned(&mut one);
        one.resize(one.len().next_multiple_of(4), 0);
        body.extend((one.len() as u32).to_be_bytes());
        body.extend(one);
    }
    let tiles: Vec<u8> =
        patterns.list.iter().filter_map(|p| Some(pattern::write(&p.id, &p.name, p.tile.as_deref()?))).flatten().collect();
    let mut out = vec![0, 2];
    out.extend(b"8BSL");
    out.extend([0, 3]);
    out.extend((tiles.len() as u32).to_be_bytes());
    out.extend(tiles);
    out.extend((list.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

pub fn read_asl(data: &[u8]) -> Result<Vec<UserStyle>, String> {
    let mut r = Reader::new(data);
    let (version, key) = (r.u16()?, r.array::<4>()?);
    if version != 2 || key != *b"8BSL" {
        return Err("This is not a Photoshop style file".into());
    }
    r.u16()?;
    let size = r.u32()? as usize;
    let patterns = Patterns { list: pattern::parse(r.take(size)?), known: 0 };
    let count = (r.u32()? as usize).min(MAX_STYLES);
    let mut out = Vec::new();
    for i in 0..count {
        let size = r.u32()? as usize;
        let block = r.take(size)?;
        let (head, used) = Descriptor::parse_versioned(block)?;
        let (body, _) = Descriptor::parse_versioned(block.get(used..).unwrap_or(&[]))?;
        // The names of the styles from Photoshop have the form "$$$/key=Name".
        let name = head.text("Nm  ").unwrap_or("").trim_end_matches('\0');
        let name = if name.starts_with("$$$") { name.rsplit_once('=').map_or(name, |n| n.1) } else { name };
        let name = if name.is_empty() { format!("Style {}", i + 1) } else { name.to_string() };
        let mut style = body.descriptor("Lefx").map(|d| effects::from_descriptor(d, Light::default(), &patterns)).unwrap_or_default();
        style.enabled = true;
        out.push(UserStyle { name, style, options: BlendOptions::default() });
    }
    if out.is_empty() { Err("The file has no styles".into()) } else { Ok(out) }
}
