//! The commands of the area.

use serde_json::{Value, json};

use super::icc::{Intent, Space};
use super::profiles::{self, from_params};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params};

pub const COMMANDS: &[CommandSpec] = &[CommandSpec {
    id: "image.convertColors",
    label: "Convert Color Values…",
    menu: "Image",
    shortcut: None,
    description: "Convert color numbers from one profile to another profile, without a change of the document",
}];

const CONVERT_COLORS: &[ParamSpec] = &[];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "image.convertColors" => CONVERT_COLORS,
        _ => &[],
    }
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "image.convertColors" => convert_colors(session, &p),
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// The value 1 of a device channel in the numbers of a command.
fn scale_of(space: Space) -> f64 {
    match space {
        Space::Rgb | Space::Gray => 255.0,
        Space::Lab | Space::Xyz => 1.0,
        _ => 100.0,
    }
}

fn intent(p: &Params, default: Intent) -> Result<Intent, String> {
    choice(p, "intent", Intent::NAMES, default.index()).map(Intent::from_index)
}

/// The index of the text in `names`, without a check of upper and lower case.
fn choice(p: &Params, key: &str, names: &[&str], default: usize) -> Result<usize, String> {
    let Some(v) = p.str(key)? else { return Ok(default) };
    names.iter().position(|n| n.eq_ignore_ascii_case(v)).ok_or_else(|| format!("`{key}` must be one of: {}", names.join(", ")))
}

fn convert_colors(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let from = from_params(session, p, "from", "fromPath", "Document")?;
    let to = from_params(session, p, "to", "toPath", "Press")?;
    let settings = &session.v5.color.settings;
    let intent = intent(p, settings.intent)?;
    let bpc = p.bool("blackPointCompensation", settings.bpc)?;
    let t = profiles::between(&from.profile, &to.profile, intent, bpc)?;
    let colors = p.array("colors")?.ok_or("Missing `colors`: a list of colors, for example [[255, 128, 0]]")?;
    let (a, b) = (scale_of(t.from), scale_of(t.to));
    let mut out = Vec::with_capacity(colors.len());
    for c in colors {
        let values: Option<Vec<f64>> = c.as_array().map(|c| c.iter().filter_map(|v| v.as_f64()).map(|v| v / a).collect());
        let values = values.filter(|v| v.len() == t.from.channels()).ok_or_else(|| {
            format!("Each color of `colors` must have {} numbers for {}", t.from.channels(), t.from.name())
        })?;
        let r = t.eval(&values);
        out.push(r[..t.to.channels()].iter().map(|v| (v * b * 1e6).round() / 1e6).collect::<Vec<_>>());
    }
    Ok(json!({
        "from": from.profile.description,
        "to": to.profile.description,
        "intent": intent.name(),
        "blackPointCompensation": bpc,
        "colors": out,
    }))
}
