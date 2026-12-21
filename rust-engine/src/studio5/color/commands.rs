//! The commands of the area.

use std::sync::Arc;

use serde_json::{Value, json};

use super::builtin::{self, Loaded};
use super::gamut;
use super::icc::{Intent, Profile, Space};
use super::ink::{BlackGeneration, Press};
use super::manage::{self, Options};
use super::names;
use super::profiles::{self, details, from_params, summary};
use super::spaces::*;
use super::state::{Policy, ProofTarget};
use super::transform::{from_lab, round_trip, to_lab};
use super::writer::Version;
use crate::rt_core::color::Rgba8;
use crate::session::{CommandSpec, StudioSession};
use crate::studio_pro3::ColorProfile;
use crate::studio5::params::{ParamSpec, Params, Unit};

const fn spec(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    spec("edit.assignProfile", "Assign Profile…", "Edit", "Give the document an ICC profile without a change of the pixel numbers"),
    spec("edit.convertToProfile", "Convert to Profile…", "Edit", "Change all colors of the document to another ICC profile and keep the appearance"),
    spec("edit.colorSettings", "Color Settings…", "Edit", "Set the working spaces, the policies and the default conversion options"),
    spec("edit.customCmyk", "Custom CMYK Profile…", "Edit", "Calculate a press profile from ink limit, black generation and dot gain"),
    spec("edit.loadProfile", "Load Color Profile…", "Edit", "Read an ICC file and use it for the document, the press, the proof or a working space"),
    spec("edit.saveProfile", "Save Color Profile…", "Edit", "Write a color profile to an ICC file"),
    spec("edit.profileInfo", "Color Profile Information…", "Edit", "Show the data and the tags of a color profile"),
    spec("edit.listProfiles", "List Color Profiles", "Edit", "List the built-in profiles and the profiles in use"),
    spec("view.proofSetup", "Proof Setup…", "View", "Select the device and the options of the soft proof, and set the soft proof on"),
    spec("view.proofColors", "Proof Colors", "View", "Set the soft proof on or off. The optional parameter `enabled` gives the state"),
    spec(
        "view.gamutWarning",
        "Gamut Warning",
        "View",
        "Mark colors that the proof device cannot make. Optional parameters: `enabled`, `color`, `opacity`, `threshold`",
    ),
    spec("view.gamutData", "Gamut Boundary Data…", "View", "Calculate the gamut surface of a profile in Lab for a 3D view"),
    spec("image.colorValues", "Color Values…", "Image", "Show a color in all color spaces, with the ink amounts and the nearest named color"),
    spec(
        "image.convertColors",
        "Convert Color Values…",
        "Image",
        "Convert color numbers from one profile to another profile, without a change of the document",
    ),
    spec("image.colorHarmony", "Color Harmony…", "Image", "Calculate colors that fit a base color"),
    spec("image.contrastCheck", "Contrast Check…", "Image", "Calculate the WCAG 2 contrast ratio of two colors and the nearest color that passes"),
    spec("image.colorDifference", "Color Difference…", "Image", "Calculate the CIE color differences of two colors: 1976, 1994 and 2000"),
    spec("image.colorTemperature", "Color Temperature…", "Image", "Calculate the color of a light source from its temperature"),
];

const ICC: &[&str] = &["icc", "icm"];
const ANY_PROFILE: &[&str] = &[
    "sRGB",
    "Display P3",
    "Adobe RGB compatible",
    "ProPhoto compatible",
    "Rec. 709",
    "Rec. 2020",
    "Linear sRGB",
    "Gray Gamma 2.2",
    "Gray Dot Gain 20%",
    "Lab D50",
    "RattleCraft Coated 300%",
    "Document",
    "Press",
    "Working RGB",
    "Working Gray",
    "File",
];
const DOCUMENT: usize = 11;
const PRESS: usize = 12;
const ASSIGN: &[&str] = &[
    "sRGB",
    "Display P3",
    "Adobe RGB compatible",
    "ProPhoto compatible",
    "Rec. 709",
    "Rec. 2020",
    "Linear sRGB",
    "Gray Gamma 2.2",
    "Gray Dot Gain 20%",
    "Working RGB",
    "Working Gray",
    "None",
    "File",
];
const DESTINATIONS: &[&str] = &[
    "sRGB",
    "Display P3",
    "Adobe RGB compatible",
    "ProPhoto compatible",
    "Rec. 709",
    "Rec. 2020",
    "Linear sRGB",
    "Gray Gamma 2.2",
    "Gray Dot Gain 20%",
    "RattleCraft Coated 300%",
    "Press",
    "Working RGB",
    "Working Gray",
    "File",
];
const WORKING_RGB: &[&str] = &["sRGB", "Display P3", "Adobe RGB compatible", "ProPhoto compatible", "Rec. 709", "Rec. 2020", "Linear sRGB", "File"];
const WORKING_GRAY: &[&str] = &["Gray Gamma 2.2", "Gray Dot Gain 20%", "File"];
const WORKING_CMYK: &[&str] = &["RattleCraft Coated 300%", "File"];
const PROOF_DEVICES: &[&str] = &[
    "Press",
    "RattleCraft Coated 300%",
    "sRGB",
    "Display P3",
    "Adobe RGB compatible",
    "ProPhoto compatible",
    "Rec. 709",
    "Rec. 2020",
    "Gray Gamma 2.2",
    "Gray Dot Gain 20%",
    "File",
];
const LOAD_USES: &[&str] = &["auto", "document", "press", "proof", "workingRgb", "workingGray", "workingCmyk"];
const CMYK_USES: &[&str] = &["document", "working", "none"];

const fn profile_param(options: &'static [&'static str], default: usize) -> ParamSpec {
    ParamSpec::choice("profile", "Profile", options, default)
}
const PATH: ParamSpec = ParamSpec::file("path", "ICC file", ICC, false);
const INTENT: ParamSpec = ParamSpec::choice("intent", "Rendering intent", Intent::NAMES, 1);
const BPC: ParamSpec = ParamSpec::bool("blackPointCompensation", "Black point compensation", true);
const DITHER: ParamSpec = ParamSpec::bool("dither", "Dither", true);

pub fn params(id: &str) -> &'static [ParamSpec] {
    const {
        assert!(DOCUMENT < ANY_PROFILE.len() && PRESS < ANY_PROFILE.len());
    }
    match id {
        "edit.assignProfile" => const { &[profile_param(ASSIGN, 0), PATH] },
        "edit.convertToProfile" => {
            const { &[profile_param(DESTINATIONS, 0), PATH, INTENT, BPC, DITHER, ParamSpec::bool("flatten", "Flatten image", false)] }
        }
        "edit.colorSettings" => {
            const {
                &[
                    ParamSpec::choice("workingRgb", "Working space RGB", WORKING_RGB, 0),
                    ParamSpec::file("workingRgbPath", "RGB profile file", ICC, false),
                    ParamSpec::choice("workingGray", "Working space gray", WORKING_GRAY, 0),
                    ParamSpec::file("workingGrayPath", "Gray profile file", ICC, false),
                    ParamSpec::choice("workingCmyk", "Working space CMYK", WORKING_CMYK, 0),
                    ParamSpec::file("workingCmykPath", "CMYK profile file", ICC, false),
                    ParamSpec::choice("rgbPolicy", "Policy RGB", Policy::NAMES, 0),
                    ParamSpec::choice("grayPolicy", "Policy gray", Policy::NAMES, 0),
                    ParamSpec::choice("cmykPolicy", "Policy CMYK", Policy::NAMES, 0),
                    INTENT,
                    BPC,
                    DITHER,
                ]
            }
        }
        "edit.customCmyk" => {
            const {
                &[
                    ParamSpec::text("name", "Name", "Custom CMYK"),
                    ParamSpec::float("inkLimit", "Total ink limit", Unit::Percent, 150.0, 400.0, 300.0),
                    ParamSpec::float("blackLimit", "Black ink limit", Unit::Percent, 0.0, 100.0, 100.0),
                    ParamSpec::choice("blackGeneration", "Black generation", BlackGeneration::NAMES, 2),
                    ParamSpec::float("dotGain", "Dot gain of the colors", Unit::Percent, 0.0, 24.0, 13.0),
                    ParamSpec::float("blackDotGain", "Dot gain of black", Unit::Percent, 0.0, 24.0, 16.0),
                    ParamSpec::choice("use", "Use as", CMYK_USES, 0),
                    ParamSpec::file("path", "Save as ICC file", ICC, true),
                ]
            }
        }
        "edit.loadProfile" => const { &[PATH, ParamSpec::choice("use", "Use as", LOAD_USES, 0)] },
        "edit.saveProfile" => {
            const {
                &[
                    profile_param(ANY_PROFILE, DOCUMENT),
                    ParamSpec::choice("version", "ICC version", &["original", "2", "4"], 0),
                    ParamSpec::file("path", "ICC file", ICC, true),
                ]
            }
        }
        "edit.profileInfo" => const { &[profile_param(ANY_PROFILE, DOCUMENT), PATH] },
        "view.proofSetup" => {
            const {
                &[
                    profile_param(PROOF_DEVICES, 0),
                    PATH,
                    INTENT,
                    BPC,
                    ParamSpec::bool("simulatePaper", "Simulate paper color", false),
                    ParamSpec::bool("simulateBlackInk", "Simulate black ink", false),
                    ParamSpec::bool("preserveNumbers", "Preserve numbers", false),
                ]
            }
        }
        "view.gamutData" => {
            const { &[profile_param(ANY_PROFILE, PRESS), PATH, ParamSpec::int("steps", "Steps for each edge", Unit::None, 2, 32, 12)] }
        }
        "image.colorValues" => const { &[ParamSpec::color("color", "Color", [255, 128, 0])] },
        "image.convertColors" => {
            const {
                &[
                    ParamSpec::choice("from", "From", ANY_PROFILE, DOCUMENT),
                    ParamSpec::file("fromPath", "Source ICC file", ICC, false),
                    ParamSpec::choice("to", "To", ANY_PROFILE, PRESS),
                    ParamSpec::file("toPath", "Destination ICC file", ICC, false),
                    INTENT,
                    BPC,
                ]
            }
        }
        "image.colorHarmony" => {
            const {
                &[
                    ParamSpec::color("color", "Base color", [255, 128, 0]),
                    ParamSpec::choice("rule", "Rule", Harmony::NAMES, 0),
                    ParamSpec::float("angle", "Angle", Unit::Degrees, 1.0, 90.0, 30.0),
                    ParamSpec::bool("perceptual", "Equal lightness (Oklch)", true),
                ]
            }
        }
        "image.contrastCheck" => {
            const {
                &[
                    ParamSpec::color("color", "Text color", [96, 96, 96]),
                    ParamSpec::color("background", "Background", [255, 255, 255]),
                    ParamSpec::float("target", "Contrast to reach", Unit::None, 1.0, 21.0, 4.5),
                ]
            }
        }
        "image.colorDifference" => {
            const { &[ParamSpec::color("color", "Color", [255, 0, 0]), ParamSpec::color("reference", "Reference", [250, 0, 0])] }
        }
        "image.colorTemperature" => const { &[ParamSpec::float("kelvin", "Temperature in kelvin", Unit::None, 1000.0, 25000.0, 6500.0)] },
        _ => &[],
    }
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "edit.assignProfile" => assign(session, &p),
        "edit.convertToProfile" => convert(session, &p),
        "edit.colorSettings" => color_settings(session, &p),
        "edit.customCmyk" => custom_cmyk(session, &p),
        "edit.loadProfile" => load_profile(session, &p),
        "edit.saveProfile" => save_profile(session, &p),
        "edit.profileInfo" => Ok(details(&from_params(session, &p, "profile", "path", "Document")?.profile)),
        "edit.listProfiles" => Ok(list_profiles(session)),
        "view.proofSetup" => proof_setup(session, &p),
        "view.proofColors" => proof_colors(session, &p),
        "view.gamutWarning" => gamut_warning(session, &p),
        "view.gamutData" => gamut_data(session, &p),
        "image.colorValues" => color_values(session, &p),
        "image.convertColors" => convert_colors(session, &p),
        "image.colorHarmony" => color_harmony(&p),
        "image.contrastCheck" => contrast_check(&p),
        "image.colorDifference" => color_difference(session, &p),
        "image.colorTemperature" => color_temperature(&p),
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// The index of the text in `names`, without a check of upper and lower case.
fn choice(p: &Params, key: &str, names: &[&str], default: usize) -> Result<usize, String> {
    let Some(v) = p.str(key)? else { return Ok(default) };
    names.iter().position(|n| n.eq_ignore_ascii_case(v)).ok_or_else(|| format!("`{key}` must be one of: {}", names.join(", ")))
}

fn intent(p: &Params, default: Intent) -> Result<Intent, String> {
    choice(p, "intent", Intent::NAMES, default.index()).map(Intent::from_index)
}

fn color(p: &Params, key: &str, default: [u8; 3]) -> Result<[u8; 3], String> {
    let c = p.color(key, Rgba8::new(default[0], default[1], default[2], 255))?;
    Ok([c.r, c.g, c.b])
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn round(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (v * k).round() / k
}

fn has_profile(p: &Params, key: &str, path: &str) -> bool {
    p.has(key) || p.has(path)
}

fn assign(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    if !p.has("path") && p.str("profile")?.is_some_and(|n| n.eq_ignore_ascii_case("none")) {
        return manage::assign(session, None);
    }
    let to = from_params(session, p, "profile", "path", "sRGB")?;
    manage::assign(session, Some(&to))
}

fn convert(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let to = from_params(session, p, "profile", "path", "sRGB")?;
    let s = &session.v5.color.settings;
    let o = Options {
        intent: intent(p, s.intent)?,
        bpc: p.bool("blackPointCompensation", s.bpc)?,
        dither: p.bool("dither", s.dither)?,
        flatten: p.bool("flatten", false)?,
    };
    manage::convert(session, &to, &o)
}

/// Checks that a profile can be a working space.
fn for_space(l: Loaded, space: Space) -> Result<Loaded, String> {
    if l.profile.space != space || !l.profile.can_read() || !l.profile.can_write() {
        return Err(format!("The profile \"{}\" cannot be a {} working space", l.profile.description, space.name()));
    }
    Ok(l)
}

fn settings_json(session: &StudioSession) -> Value {
    let s = &session.v5.color.settings;
    json!({
        "workingRgb": profiles::working(session, Space::Rgb).profile.description,
        "workingGray": profiles::working(session, Space::Gray).profile.description,
        "workingCmyk": profiles::working(session, Space::Cmyk).profile.description,
        "rgbPolicy": s.rgb_policy.name(),
        "grayPolicy": s.gray_policy.name(),
        "cmykPolicy": s.cmyk_policy.name(),
        "intent": s.intent.name(),
        "blackPointCompensation": s.bpc,
        "dither": s.dither,
    })
}

/// Parameters that are not present keep their value.
fn color_settings(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let mut s = session.v5.color.settings.clone();
    for (key, path, space) in [
        ("workingRgb", "workingRgbPath", Space::Rgb),
        ("workingGray", "workingGrayPath", Space::Gray),
        ("workingCmyk", "workingCmykPath", Space::Cmyk),
    ] {
        if has_profile(p, key, path) {
            let l = for_space(from_params(session, p, key, path, "sRGB")?, space)?;
            let slot = match space {
                Space::Gray => &mut s.working_gray,
                Space::Cmyk => &mut s.working_cmyk,
                _ => &mut s.working_rgb,
            };
            *slot = Some(l.bytes);
        }
    }
    for (key, policy) in [("rgbPolicy", &mut s.rgb_policy), ("grayPolicy", &mut s.gray_policy), ("cmykPolicy", &mut s.cmyk_policy)] {
        *policy = Policy::from_index(choice(p, key, Policy::NAMES, *policy as usize)?);
    }
    s.intent = intent(p, s.intent)?;
    s.bpc = p.bool("blackPointCompensation", s.bpc)?;
    s.dither = p.bool("dither", s.dither)?;
    session.v5.color.settings = s;
    Ok(settings_json(session))
}

fn custom_cmyk(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let mut press = Press::coated();
    let name = p.str_or("name", "Custom CMYK")?.trim();
    press.name = if name.is_empty() { "Custom CMYK".into() } else { name.chars().take(200).collect() };
    press.ink_limit = p.f32("inkLimit", 300.0, 150.0..=400.0)? as f64 / 100.0;
    press.black_limit = p.f32("blackLimit", 100.0, 0.0..=100.0)? as f64 / 100.0;
    press.black = BlackGeneration::from_index(choice(p, "blackGeneration", BlackGeneration::NAMES, 2)?);
    let gain = p.f32("dotGain", 13.0, 0.0..=24.0)? as f64 / 100.0;
    press.gain = [gain, gain, gain, p.f32("blackDotGain", 16.0, 0.0..=24.0)? as f64 / 100.0];
    let usage = choice(p, "use", CMYK_USES, 0)?;
    let l = Loaded::new(super::ink::profile(&press)?)?;
    let path = match p.str("path")?.filter(|s| !s.is_empty()) {
        Some(path) => Some(session.io.write(path, &l.bytes)?),
        None => None,
    };
    match usage {
        0 => {
            session.push_history("Custom CMYK Profile");
            session.v5.color.press_profile = Some(l.bytes.clone());
        }
        1 => session.v5.color.settings.working_cmyk = Some(l.bytes.clone()),
        _ => {}
    }
    let mut v = summary(&l.profile);
    v["bytes"] = json!(l.bytes.len());
    v["use"] = json!(CMYK_USES[usage]);
    v["path"] = json!(path);
    Ok(v)
}

fn load_profile(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let l = profiles::from_file(session, p.required_str("path")?)?;
    let mut usage = choice(p, "use", LOAD_USES, 0)?;
    if usage == 0 {
        usage = if l.profile.space == Space::Cmyk { 2 } else { 1 };
    }
    let mut v = summary(&l.profile);
    match usage {
        1 => v["result"] = manage::assign(session, Some(&l))?,
        2 => {
            let l = for_space(l, Space::Cmyk)?;
            session.push_history("Load Press Profile");
            session.v5.color.press_profile = Some(l.bytes);
        }
        3 => v["result"] = set_proof(session, &l, ProofTarget::Profile(l.bytes.clone()), &Params(&Value::Null))?,
        4 => session.v5.color.settings.working_rgb = Some(for_space(l, Space::Rgb)?.bytes),
        5 => session.v5.color.settings.working_gray = Some(for_space(l, Space::Gray)?.bytes),
        _ => session.v5.color.settings.working_cmyk = Some(for_space(l, Space::Cmyk)?.bytes),
    }
    v["use"] = json!(LOAD_USES[usage]);
    Ok(v)
}

fn save_profile(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let l = profiles::by_name(session, p.str_or("profile", "Document")?)?;
    let version = choice(p, "version", &["original", "2", "4"], 0)?;
    let bytes: Arc<Vec<u8>> = if version == 0 || l.profile.version.0 as usize == [0, 2, 4][version] {
        l.bytes.clone()
    } else {
        let index = builtin::index_of(&l.profile).filter(|i| *i != builtin::COATED);
        let v = if version == 1 { Version::V2 } else { Version::V4 };
        let made = index.and_then(|i| builtin::build(i, v));
        Arc::new(made.ok_or("Only the built-in RGB, gray and Lab profiles are available in the two ICC versions")?)
    };
    let name: String = l.profile.description.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(80).collect();
    let path = match p.str("path")?.filter(|s| !s.is_empty()) {
        Some(path) => session.io.write(path, &bytes)?,
        None => session.io.write(session.io.default_output(&format!("{name}.icc")), &bytes)?,
    };
    let mut v = summary(&Profile::parse(&bytes)?);
    v["path"] = json!(path);
    v["bytes"] = json!(bytes.len());
    Ok(v)
}

fn list_profiles(session: &StudioSession) -> Value {
    let built: Vec<Value> = (0..builtin::NAMES.len())
        .map(|i| {
            let mut v = summary(&builtin::get(i).profile);
            v["name"] = json!(builtin::NAMES[i]);
            v
        })
        .collect();
    let color = &session.v5.color;
    json!({
        "builtIn": built,
        "document": color.document_profile.as_ref().map(|_| summary(&profiles::document(session).profile)),
        "press": summary(&profiles::press(session).profile),
        "settings": settings_json(session),
    })
}

fn proof_json(session: &StudioSession) -> Value {
    let v = super::view::current(session);
    json!({
        "enabled": v.proof,
        "device": v.target.profile.description,
        "intent": v.intent.name(),
        "blackPointCompensation": v.bpc,
        "simulatePaper": v.simulate_paper,
        "simulateBlackInk": v.simulate_black,
        "preserveNumbers": v.preserve_numbers,
        "gamutWarning": session.gamut_warning,
    })
}

fn set_proof(session: &mut StudioSession, l: &Loaded, target: ProofTarget, p: &Params) -> Result<Value, String> {
    let prof = &l.profile;
    if prof.is_link() || !prof.can_read() || !prof.can_write() {
        return Err(format!("The profile \"{}\" cannot simulate a device, because it has only one direction", prof.description));
    }
    let mut s = session.v5.color.proof.clone();
    s.intent = intent(p, Intent::RelativeColorimetric)?;
    s.bpc = p.bool("blackPointCompensation", true)?;
    s.simulate_paper = p.bool("simulatePaper", false)?;
    // The simulation of paper shows the real black too.
    s.simulate_black = p.bool("simulateBlackInk", false)? || s.simulate_paper;
    s.preserve_numbers = p.bool("preserveNumbers", false)?;
    let document = profiles::document(session).profile.space;
    if s.preserve_numbers && document != prof.space {
        return Err(format!("`preserveNumbers` needs a device with {} colors, as in the document", document.name()));
    }
    s.enabled = true;
    s.target = target;
    // The panel in the user interface shows these four spaces.
    session.proof_profile = match builtin::index_of(prof) {
        Some(builtin::DISPLAY_P3) => ColorProfile::DisplayP3,
        Some(builtin::ADOBE_RGB) => ColorProfile::AdobeRgb,
        Some(builtin::PRO_PHOTO) => ColorProfile::ProPhotoRgb,
        _ => ColorProfile::Srgb,
    };
    s.seen = session.proof_profile;
    session.v5.color.proof = s;
    Ok(proof_json(session))
}

fn proof_setup(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let l = from_params(session, p, "profile", "path", "Press")?;
    let press = !p.has("path") && p.str("profile")?.is_none_or(|n| n.eq_ignore_ascii_case("press"));
    let target = if press { ProofTarget::Press } else { ProofTarget::Profile(l.bytes.clone()) };
    set_proof(session, &l, target, p)
}

fn proof_colors(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let on = p.bool("enabled", !super::view::current(session).proof)?;
    let proof = &mut session.v5.color.proof;
    if session.proof_profile != proof.seen && !on {
        // The selection in the panel was the active proof.
        session.proof_profile = proof.seen;
    }
    proof.enabled = on;
    Ok(proof_json(session))
}

fn gamut_warning(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let s = &session.v5.color.proof;
    let only_look = p.has("color") || p.has("opacity") || p.has("threshold");
    let on = p.bool("enabled", only_look || !session.gamut_warning)?;
    let mark = color(p, "color", s.warning_color)?;
    let opacity = p.f32("opacity", s.warning_opacity * 100.0, 0.0..=100.0)? / 100.0;
    let threshold = p.f32("threshold", s.threshold, 0.1..=50.0)?;
    let s = &mut session.v5.color.proof;
    (s.warning_color, s.warning_opacity, s.threshold) = (mark, opacity, threshold);
    session.gamut_warning = on;
    let mut v = proof_json(session);
    v["color"] = json!(hex(mark));
    v["opacity"] = json!(round(opacity as f64 * 100.0, 2));
    v["threshold"] = json!(round(threshold as f64, 3));
    Ok(v)
}

fn gamut_data(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let l = from_params(session, p, "profile", "path", "Press")?;
    let m = gamut::mesh(&l.profile, p.u32("steps", 12, 2..=32)? as usize)?;
    Ok(json!({
        "profile": l.profile.description,
        "volume": m.volume.round(),
        "vertices": m.vertices.iter().map(|v| v.map(|x| round(x, 3))).collect::<Vec<_>>(),
        "colors": m.colors,
        "triangles": m.triangles,
    }))
}

fn color_values(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let c = color(p, "color", [session.foreground.r, session.foreground.g, session.foreground.b])?;
    let doc = profiles::document(session);
    let press = profiles::press(session);
    let settings = &session.v5.color.settings;
    let relative = Intent::RelativeColorimetric;
    let device = from_u8(c);
    let input = if doc.profile.space == Space::Gray { [relative_gray(device), 0.0, 0.0] } else { device };
    let lab = to_lab(&doc.profile, relative)?.eval3(input);
    let rgb = lab_to_srgb(lab);
    let shown = map3(rgb, |v| v.clamp(0.0, 1.0));
    let list = |v: Vec3, d: i32| v.map(|x| round(x, d));
    let percent = |v: Vec3| [round(v[0], 2), round(v[1] * 100.0, 2), round(v[2] * 100.0, 2)];
    let ink = profiles::between(&doc.profile, &press.profile, settings.intent, settings.bpc)?.eval(&input);
    let printed = delta_e_2000(lab, round_trip(&press.profile, relative)?.eval3(lab));
    let (name, near, distance) = names::nearest(shown);
    Ok(json!({
        "document": {"profile": doc.profile.description, "rgb": c, "hex": hex(c)},
        "srgb": to_u8(shown),
        "inSrgbGamut": rgb.iter().all(|v| (-0.002..=1.002).contains(v)),
        "linear": list(map3(rgb, srgb_to_linear), 5),
        "xyzD50": list(lab_to_xyz(lab), 5),
        "xyzD65": list(srgb_to_xyz_d65(rgb), 5),
        "lab": list(lab, 3),
        "lch": list(to_polar(lab), 3),
        "oklab": list(srgb_to_oklab(rgb), 5),
        "oklch": list(srgb_to_oklch(rgb), 5),
        "hsl": percent(srgb_to_hsl(shown)),
        "hsv": percent(srgb_to_hsv(shown)),
        "cmyk": ([0, 1, 2, 3].map(|i| round(ink[i].clamp(0.0, 1.0) * 100.0, 2))),
        "press": press.profile.description,
        "pressDifference": round(printed, 3),
        "nearestName": {"name": name, "hex": hex(near), "deltaE2000": round(distance, 3)},
    }))
}

fn relative_gray(v: Vec3) -> f64 {
    0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
}

/// The value 1 of a device channel in the numbers of a command.
fn scale_of(space: Space) -> f64 {
    match space {
        Space::Rgb | Space::Gray => 255.0,
        Space::Lab | Space::Xyz => 1.0,
        _ => 100.0,
    }
}

/// The same as the command `image.convertColors`. The window can ask while a preview is open: this function reads the session,
/// and a command would close the preview.
pub fn ask_colors(session: &StudioSession, params: &Value) -> Result<Value, String> {
    convert_colors(session, &Params(params))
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
        let values: Option<Vec<f64>> = c.as_array().and_then(|c| c.iter().map(|v| v.as_f64().map(|v| v / a)).collect());
        let values = values
            .filter(|v| v.len() == t.from.channels())
            .ok_or_else(|| format!("Each color of `colors` must have {} numbers for {}", t.from.channels(), t.from.name()))?;
        let r = t.eval(&values);
        out.push(r[..t.to.channels()].iter().map(|v| round(v * b, 6)).collect::<Vec<_>>());
    }
    Ok(json!({
        "from": from.profile.description,
        "to": to.profile.description,
        "intent": intent.name(),
        "blackPointCompensation": bpc,
        "colors": out,
    }))
}

fn color_harmony(p: &Params) -> Result<Value, String> {
    let base = color(p, "color", [255, 128, 0])?;
    let rule = choice(p, "rule", Harmony::NAMES, 0)?;
    let angle = p.f32("angle", 30.0, 1.0..=90.0)? as f64;
    let list = harmony(from_u8(base), Harmony::from_index(rule), angle, p.bool("perceptual", true)?);
    let colors: Vec<[u8; 3]> = list.into_iter().map(to_u8).collect();
    Ok(json!({"rule": Harmony::NAMES[rule], "colors": colors, "hex": colors.iter().map(|c| hex(*c)).collect::<Vec<_>>()}))
}

fn contrast_check(p: &Params) -> Result<Value, String> {
    let (text, back) = (color(p, "color", [96; 3])?, color(p, "background", [255; 3])?);
    let target = p.f32("target", 4.5, 1.0..=21.0)? as f64;
    let ratio = contrast_ratio(from_u8(text), from_u8(back));
    let better = nearest_with_contrast(from_u8(text), from_u8(back), target).map(to_u8);
    Ok(json!({
        "ratio": round(ratio, 3),
        "aaNormalText": ratio >= 4.5,
        "aaLargeText": ratio >= 3.0,
        "aaaNormalText": ratio >= 7.0,
        "aaaLargeText": ratio >= 4.5,
        "target": round(target, 3),
        "nearestColor": better.map(hex),
    }))
}

fn color_difference(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let (a, b) = (color(p, "color", [255, 0, 0])?, color(p, "reference", [250, 0, 0])?);
    let doc = profiles::document(session);
    let t = to_lab(&doc.profile, Intent::RelativeColorimetric)?;
    let lab = |c: [u8; 3]| {
        let v = from_u8(c);
        t.eval3(if doc.profile.space == Space::Gray { [relative_gray(v), 0.0, 0.0] } else { v })
    };
    let (x, r) = (lab(a), lab(b));
    Ok(json!({
        "lab": x.map(|v| round(v, 3)),
        "referenceLab": r.map(|v| round(v, 3)),
        "deltaE76": round(delta_e_76(r, x), 4),
        "deltaE94": round(delta_e_94(r, x), 4),
        "deltaE2000": round(delta_e_2000(r, x), 4),
    }))
}

fn color_temperature(p: &Params) -> Result<Value, String> {
    let k = p.f32("kelvin", 6500.0, 1000.0..=25000.0)? as f64;
    let c = to_u8(kelvin_to_srgb(k));
    Ok(json!({"kelvin": k, "rgb": c, "hex": hex(c), "xy": planckian_xy(k).map(|v| round(v, 5))}))
}

/// The RGB values that show a Lab color in the document profile.
pub fn lab_in_document(session: &StudioSession, lab: Vec3) -> Result<[u8; 3], String> {
    let doc = profiles::document(session);
    Ok(to_u8(from_lab(&doc.profile, Intent::RelativeColorimetric)?.rgb(lab)))
}
