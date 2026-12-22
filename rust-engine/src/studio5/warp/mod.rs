//! Liquify, puppet warp, perspective warp and warp grids.

pub mod apply;
pub mod face;
pub mod field;
pub mod geom;
pub mod liquify;
pub mod liquify_session;
pub mod patch;
pub mod perspective;
pub mod puppet;
pub mod raster;
pub mod sampler;
pub mod styles;

use std::sync::Arc;

use serde_json::Value;

use super::params::{ParamSpec, Unit};
use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[CommandSpec {
    id: "filter.faceLiquify",
    label: "Face-Aware Liquify…",
    menu: "Filter",
    shortcut: None,
    description: "Change eyes, nose, mouth and face shape with 68 landmark points from the caller",
}];

const LIQUIFY: &[ParamSpec] = &[
    ParamSpec::bool("pinEdges", "Pin Edges", true),
    ParamSpec::float("reconstruct", "Reconstruct", Unit::Percent, 0.0, 100.0, 0.0),
    ParamSpec::choice("freeze", "Freeze Mask From", &["none", "selection", "layerMask", "transparency"], 0),
    ParamSpec::bool("invertFreeze", "Invert Freeze Mask", false),
    ParamSpec::bool("linkMask", "Warp Layer Mask", true),
    ParamSpec::bool("rasterize", "Rasterize Text Layer", false),
    ParamSpec::file("meshPath", "Load Mesh", &["rcwf"], false),
    ParamSpec::file("saveMesh", "Save Mesh", &["rcwf"], true),
];

const WARP_GRID: &[ParamSpec] = &[
    ParamSpec::choice("style", "Style", patch::STYLE_CHOICES, 0),
    ParamSpec::float("bend", "Bend", Unit::Percent, -100.0, 100.0, 50.0),
    ParamSpec::float("horizontal", "Horizontal Distortion", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::float("vertical", "Vertical Distortion", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::choice("orientation", "Orientation", &["horizontal", "vertical"], 0),
    ParamSpec::int("columns", "Columns", Unit::None, 1, patch::MAX_SPLIT as i32, 1),
    ParamSpec::int("rows", "Rows", Unit::None, 1, patch::MAX_SPLIT as i32, 1),
    ParamSpec::bool("linkMask", "Warp Layer Mask", true),
    ParamSpec::bool("rasterize", "Rasterize Text Layer", false),
];

const PERSPECTIVE: &[ParamSpec] = &[
    ParamSpec::choice("straighten", "Straighten", perspective::STRAIGHTEN, 0),
    ParamSpec::bool("linkMask", "Warp Layer Mask", true),
    ParamSpec::bool("rasterize", "Rasterize Text Layer", false),
];

const PUPPET: &[ParamSpec] = &[
    ParamSpec::choice("mode", "Mode", puppet::MODES, 1),
    ParamSpec::choice("density", "Density", puppet::DENSITIES, 1),
    ParamSpec::float("expansion", "Expansion", Unit::Pixels, 0.0, 500.0, 2.0),
    ParamSpec::bool("linkMask", "Warp Layer Mask", true),
    ParamSpec::bool("rasterize", "Rasterize Text Layer", false),
];

#[derive(Clone, Default)]
pub struct State {
    /// The mesh of the last Liquify command. It is an application setting: it stays when
    /// another document opens, so the same warp can run again there.
    pub last_mesh: Option<Arc<field::Field>>,
}

impl AreaState for State {
    fn restore_from(&mut self, _snapshot: &Self) {}
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "warp"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &["filter.liquify", "edit.puppetWarp", "edit.perspectiveWarp", "edit.warpCage"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "filter.liquify" => LIQUIFY,
            "filter.faceLiquify" => face::PARAMS,
            "edit.warpCage" => WARP_GRID,
            "edit.perspectiveWarp" => PERSPECTIVE,
            "edit.puppetWarp" => PUPPET,
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        if id.starts_with("filter.")
            && let Some(result) = super::smart::apply_as_smart_filter(session, id, params)
        {
            return result;
        }
        match id {
            "filter.liquify" => liquify_session::command(session, params),
            "filter.faceLiquify" => face::command(session, params),
            "edit.warpCage" => patch::command(session, params),
            "edit.perspectiveWarp" => perspective::command(session, params),
            "edit.puppetWarp" => puppet::command(session, params),
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::geom::v2;
    use super::liquify::{Brush, Tool};
    use super::liquify_session::LiquifySession;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::json;

    /// Prints the times for a document with 1920 x 1080 pixels.
    #[test]
    #[ignore = "this is a time measurement"]
    fn measure() {
        let mut s = StudioSession::new_blank("t", 1920, 1080, Rgba8::white());
        for (i, p) in s.doc.layers[0].pixels.data.chunks_mut(4).enumerate() {
            p.copy_from_slice(&[(i / 7) as u8, (i / 1920) as u8, (i % 251) as u8, 255]);
        }
        let mut l = LiquifySession::begin(&s).unwrap();
        for (tool, name) in
            [(Tool::ForwardWarp, "forward warp"), (Tool::TwirlClockwise, "twirl"), (Tool::Smooth, "smooth"), (Tool::FreezeMask, "freeze")]
        {
            let b = Brush { size: 200.0, ..Brush::default() };
            l.begin_stroke(tool, b, v2(400.0, 400.0), 1.0);
            let mut times: Vec<f64> = (1..=60)
                .map(|i| {
                    let t = Instant::now();
                    l.stroke_to(v2(400.0 + i as f64 * 15.0, 400.0 + i as f64 * 4.0), 1.0);
                    t.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            l.end_stroke();
            times.sort_by(f64::total_cmp);
            println!("stroke step, {name}, 200 px brush, 15.5 px movement: median {:.2} ms, largest {:.2} ms", times[30], times[59]);
        }
        let t = Instant::now();
        l.restore_all();
        println!("complete preview: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        let runs = [
            ("filter.liquify", json!({"strokes": [{"size": 300, "points": [[400, 400], [900, 500]]}]})),
            ("edit.warpCage", json!({"style": "arc", "bend": 40})),
            ("edit.perspectiveWarp", json!({"corners": [[0.1, 0.05], [0.9, 0.0], [1.0, 1.0], [0.0, 0.9]]})),
            (
                "edit.puppetWarp",
                json!({"pins": [{"x": 100, "y": 100}, {"x": 1800, "y": 100}, {"x": 960, "y": 540, "toX": 1060, "toY": 440}, {"x": 100, "y": 1000}, {"x": 1800, "y": 1000}]}),
            ),
        ];
        for (id, params) in runs {
            let t = Instant::now();
            s.dispatch(id, &params).unwrap();
            println!("{id}: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
            s.undo();
        }
    }
}
