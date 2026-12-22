//! Photoshop action files (`.atn`, version 16).
//!
//! The file has one action set. Each step is an event with a descriptor. An event with an equal
//! command becomes this command. All other events stay as they are, so the program can write
//! them again. The reader checks each length and never trusts a count.

use std::sync::Arc;

use serde_json::{Value, json};

use super::expr::command_exists;
use super::model::{Action, ActionSet, EventStep, FunctionKey, ID_PLAY, Library, MAX_ACTIONS, MAX_STEPS, Step, StepKind};
use crate::studio5::blend;
use crate::studio5::descriptor::{Descriptor, Item, RefItem};

const VERSION: u32 = 16;
/// Largest text in bytes or UTF-16 units.
const MAX_TEXT: u32 = 1 << 16;

pub fn is_atn(bytes: &[u8]) -> bool {
    bytes.starts_with(&VERSION.to_be_bytes())
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).ok_or_else(|| format!("The ATN file ends too early at byte {}", self.at))?;
        let out = &self.b[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn unicode(&mut self) -> Result<String, String> {
        let n = self.u32()?;
        if n > MAX_TEXT {
            return Err(format!("A name in the ATN file has {n} characters"));
        }
        let units: Vec<u16> = self.take(n as usize * 2)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        Ok(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
    }

    fn ascii(&mut self) -> Result<String, String> {
        let n = self.u32()?;
        if n > MAX_TEXT {
            return Err(format!("A text in the ATN file has {n} bytes"));
        }
        Ok(self.take(n as usize)?.iter().map(|b| *b as char).collect::<String>().trim_end_matches('\0').to_string())
    }
}

/// Reads one action set. The notes name the events without an equal command.
pub fn read(bytes: &[u8]) -> Result<(Library, Vec<String>), String> {
    let mut r = Reader { b: bytes, at: 0 };
    let version = r.u32()?;
    if version != VERSION {
        return Err(format!("This ATN file has the version {version}. The program reads version {VERSION}."));
    }
    let mut set = ActionSet { name: clean(r.unicode()?, "Actions"), actions: Vec::new() };
    r.u8()?;
    let count = r.u32()? as usize;
    if count > MAX_ACTIONS {
        return Err(format!("The ATN file has {count} actions. The limit is {MAX_ACTIONS}."));
    }
    let mut kept: Vec<(String, usize)> = Vec::new();
    let mut total = 0usize;
    for n in 0..count {
        let key = r.u16()?;
        let (shift, command) = (r.u8()? != 0, r.u8()? != 0);
        let color = r.u16()?;
        let name = clean(r.unicode()?, &format!("Action {}", n + 1));
        r.u8()?;
        let items = r.u32()? as usize;
        total = total.saturating_add(items);
        if total > MAX_STEPS {
            return Err(format!("The ATN file has more than {MAX_STEPS} steps"));
        }
        let mut steps = Vec::new();
        for _ in 0..items {
            let _expanded = r.u8()?;
            let enabled = r.u8()? != 0;
            let dialog = r.u8()? != 0;
            let _options = r.u8()?;
            let tag = r.take(4)?;
            let code = match tag {
                b"TEXT" => r.ascii()?,
                b"long" => r.take(4)?.iter().map(|b| *b as char).collect(),
                _ => return Err(format!("Action \"{name}\" has a damaged step {} at byte {}", steps.len() + 1, r.at)),
            };
            let title = r.ascii()?;
            let start = r.at;
            let descriptor = match r.u32()? {
                0 => None,
                u32::MAX => {
                    let (d, used) = Descriptor::parse(&bytes[r.at..]).map_err(|e| format!("Action \"{name}\", step {}: {e}", steps.len() + 1))?;
                    r.take(used)?;
                    Some(d)
                }
                _ => return Err(format!("Action \"{name}\" has a damaged step {} at byte {start}", steps.len() + 1)),
            };
            let mut step = match command_of(&code, descriptor.as_ref()) {
                Some(step) if command_exists(step.id()) || !matches!(step.kind, StepKind::Command { .. }) => step,
                _ => {
                    let title = if title.is_empty() { code.clone() } else { title };
                    match kept.iter_mut().find(|k| k.0 == title) {
                        Some(k) => k.1 += 1,
                        None => kept.push((title.clone(), 1)),
                    }
                    let mut data = Vec::new();
                    if let Some(d) = &descriptor {
                        d.write(&mut data);
                    }
                    Step::new(StepKind::Event(Arc::new(EventStep { name: title, code, descriptor: data })))
                }
            };
            step.enabled = enabled;
            step.dialog = dialog && matches!(step.kind, StepKind::Command { .. });
            steps.push(step);
        }
        let key = (1..=15)
            .contains(&key)
            .then(|| FunctionKey::parse(&format!("{}{}F{key}", if command { "Cmd+" } else { "" }, if shift { "Shift+" } else { "" })).ok())
            .flatten();
        set.actions.push(Action { key, color: if color < 8 { color as u8 } else { 0 }, ..Action::new(name, steps) });
    }
    let mut notes: Vec<String> =
        kept.iter().map(|(n, c)| format!("{c} x \"{n}\" has no equal command. The step stays in the action and does not run.")).collect();
    if r.at < bytes.len() {
        notes.push(format!("The file has {} more bytes after the last action", bytes.len() - r.at));
    }
    Ok((Library { sets: vec![set] }, notes))
}

fn clean(name: String, fallback: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(255).collect();
    if n.trim().is_empty() { fallback.into() } else { n }
}

fn unicode(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().chain([0]).collect();
    out.extend((units.len() as u32).to_be_bytes());
    out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
}

fn ascii(out: &mut Vec<u8>, s: &str) {
    let bytes: Vec<u8> = s.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend(bytes);
}

/// Writes one action set. The notes name the steps that Photoshop does not have.
pub fn write(set: &ActionSet) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut out = VERSION.to_be_bytes().to_vec();
    let mut notes = Vec::new();
    unicode(&mut out, &set.name);
    out.push(1);
    out.extend((set.actions.len() as u32).to_be_bytes());
    for a in &set.actions {
        let key = a.key.map(|k| k.to_string()).unwrap_or_default();
        let number = a.key.map_or(0, |k| k.number as u16);
        out.extend(number.to_be_bytes());
        out.push(key.contains("Shift") as u8);
        out.push((key.contains("Cmd") || key.contains("Ctrl")) as u8);
        out.extend((a.color as u16).to_be_bytes());
        unicode(&mut out, &a.name);
        out.push(0);
        let mut events = Vec::new();
        for (i, s) in a.steps.iter().enumerate() {
            match event_of(s) {
                Some(e) => events.push((s, e)),
                None => notes.push(format!(
                    "Action \"{}\", step {} ({}): Photoshop has no equal event, so the file does not have this step",
                    a.name,
                    i + 1,
                    s.id()
                )),
            }
        }
        out.extend((events.len() as u32).to_be_bytes());
        for (s, e) in events {
            out.extend([0, s.enabled as u8, s.dialog as u8, if s.dialog { 0 } else { 2 }]);
            if e.code.len() == 4 && e.code.is_ascii() {
                out.extend(b"long");
                out.extend(e.code.bytes());
            } else {
                out.extend(b"TEXT");
                ascii(&mut out, &e.code);
            }
            ascii(&mut out, &e.name);
            if e.descriptor.is_empty() {
                out.extend([0; 4]);
            } else {
                out.extend([0xff; 4]);
                out.extend(&e.descriptor);
            }
        }
    }
    Ok((out, notes))
}

/// Commands and events without parameters: command, event, title.
const PLAIN: &[(&str, &str, &str)] = &[
    ("edit.copy", "copy", "Copy"),
    ("edit.copyMerged", "CpyM", "Copy Merged"),
    ("edit.cut", "cut ", "Cut"),
    ("edit.paste", "past", "Paste"),
    ("select.inverse", "Invs", "Inverse"),
    ("layer.flattenImage", "FltI", "Flatten Image"),
    ("layer.mergeDown", "Mrg2", "Merge Layers"),
    ("filter.stylize.findEdges", "FndE", "Find Edges"),
    ("filter.stylize.solarize", "Slrz", "Solarize"),
    ("filter.blur.blurMore", "BlrM", "Blur More"),
    ("filter.sharpen.sharpen", "Shrp", "Sharpen"),
    ("filter.render.clouds", "Clds", "Clouds"),
    ("image.adjustments.equalize", "Eqlz", "Equalize"),
];

/// Adjustments that work directly on the pixels.
const DIRECT: &[(&str, &str, &str)] = &[("image.adjustments.invert", "Invr", "Invert"), ("image.adjustments.desaturate", "Dstt", "Desaturate")];

/// Events with one number: command, parameter, event, descriptor key, unit, title.
const ONE_NUMBER: &[(&str, &str, &str, &str, &[u8; 4], &str)] = &[
    ("filter.blur.gaussianBlur", "radius", "GsnB", "Rds ", b"#Pxl", "Gaussian Blur"),
    ("filter.other.highPass", "radius", "HghP", "Rds ", b"#Pxl", "High Pass"),
    ("filter.noise.median", "radius", "Mdn ", "Rds ", b"#Pxl", "Median"),
    ("filter.pixelate.mosaic", "cell", "Msc ", "ClSz", b"#Pxl", "Mosaic"),
    ("select.modify.feather", "radius", "Fthr", "Rds ", b"#Pxl", "Feather"),
    ("select.modify.expand", "radius", "Expn", "By  ", b"#Pxl", "Expand"),
    ("select.modify.contract", "radius", "Cntc", "By  ", b"#Pxl", "Contract"),
    ("select.modify.smooth", "radius", "Smth", "Rds ", b"#Pxl", "Smooth"),
    ("select.modify.border", "width", "Brdr", "Wdth", b"#Pxl", "Border"),
    ("filter.distort.twirl", "angle", "Twrl", "Angl", b"int ", "Twirl"),
    ("filter.distort.spherize", "amount", "Sphr", "Amnt", b"int ", "Spherize"),
    ("filter.distort.pinch", "amount", "Pnch", "Amnt", b"int ", "Pinch"),
];

const MODES: &[(&str, &str)] = &[
    ("image.mode.rgb", "RGBM"),
    ("image.mode.grayscale", "Grys"),
    ("image.mode.cmyk", "CMYM"),
    ("image.mode.lab", "LbCM"),
    ("image.mode.indexed", "IndC"),
    ("image.mode.bitmap", "BtmM"),
];

/// A number for a command. Many commands take only whole numbers.
fn whole(n: f64) -> Value {
    json!(n.round().clamp(-1.0e9, 1.0e9) as i64)
}

fn cmd(id: &str, params: Value) -> Option<Step> {
    Some(Step::command(id, params))
}

/// The class or the first enum of the target reference.
fn target(d: &Descriptor) -> (String, String) {
    let Some(Item::Reference(r)) = d.get("null") else { return Default::default() };
    match r.first() {
        Some(RefItem::Property { class, key, .. }) => (class.clone(), key.clone()),
        Some(RefItem::Class { class, .. }) => (class.clone(), String::new()),
        Some(RefItem::Enum { class, value, .. }) => (class.clone(), value.clone()),
        Some(RefItem::Name { class, value, .. }) => (class.clone(), value.clone()),
        _ => Default::default(),
    }
}

/// The step with the same effect as an event.
fn command_of(code: &str, d: Option<&Descriptor>) -> Option<Step> {
    if let Some(p) = PLAIN.iter().find(|p| p.1 == code) {
        // "Merge Layers" and "Paste" with options do something else.
        return if d.is_none_or(|d| d.items.is_empty()) || code == "past" { cmd(p.0, json!({})) } else { None };
    }
    if let Some(p) = DIRECT.iter().find(|p| p.1 == code) {
        return cmd(p.0, json!({"direct": true}));
    }
    let empty = Descriptor::default();
    let d = d.unwrap_or(&empty);
    let n = |key: &str| d.number(key).filter(|n| n.is_finite());
    if let Some(p) = ONE_NUMBER.iter().find(|p| p.2 == code) {
        let v = n(p.3)?;
        let v = if matches!(p.1, "radius" | "cell" | "width") { v.max(1.0) } else { v };
        return cmd(p.0, json!({p.1: whole(v)}));
    }
    match code {
        "UnsM" => cmd(
            "filter.sharpen.unsharpMask",
            json!({"radius": whole(n("Rds ")?.max(1.0)), "amount": whole(n("Amnt")?), "threshold": whole(n("Thsh").unwrap_or(0.0))}),
        ),
        "MtnB" => cmd("filter.blur.motionBlur", json!({"angle": whole(n("Angl")?), "distance": whole(n("Dstn")?)})),
        "AdNs" => cmd("filter.noise.addNoise", json!({"amount": whole(n("Nose").or(n("Amnt"))?), "mono": d.bool("Mnch").unwrap_or(false)})),
        "Thrs" => cmd("image.adjustments.threshold", json!({"level": whole(n("Lvl ")?), "direct": true})),
        "Pstr" => cmd("image.adjustments.posterize", json!({"levels": whole(n("Lvls")?), "direct": true})),
        "BrgC" => cmd(
            "image.adjustments.brightnessContrast",
            json!({"brightness": whole(n("Brgh").unwrap_or(0.0)), "contrast": whole(n("Cntr").unwrap_or(0.0)), "direct": true}),
        ),
        "vibrance" => cmd(
            "image.adjustments.vibrance",
            json!({"vibrance": whole(n("vibrance").unwrap_or(0.0)), "saturation": whole(n("Strt").unwrap_or(0.0)), "direct": true}),
        ),
        "HStr" => {
            // One adjustment for all colors has an equal command. A list for single colors has not.
            let list = d.list("Adjs")?;
            let [Item::Descriptor(a)] = list else { return None };
            if a.get("BgnR").is_some() {
                return None;
            }
            let v = |key: &str| whole(a.number(key).unwrap_or(0.0));
            cmd(
                "image.adjustments.hueSaturation",
                json!({"hue": v("H   "), "saturation": v("Strt"), "lightness": v("Lght"), "colorize": d.bool("Clrz").unwrap_or(false), "direct": true}),
            )
        }
        "Lvls" => {
            if d.bool("Auto") == Some(true) {
                return cmd("image.autoTone", json!({}));
            }
            if d.bool("AuCo") == Some(true) {
                return cmd("image.adjustments.autoContrast", json!({}));
            }
            let list = d.list("Adjs")?;
            let [Item::Descriptor(a)] = list else { return None };
            if matches!(a.get("Chnl"), Some(Item::Reference(r)) if !matches!(r.first(), Some(RefItem::Enum { value, .. }) if value == "Cmps")) {
                return None;
            }
            let pair = |key: &str, i: usize, default: i64| match a.list(key).and_then(|l| l.get(i)) {
                Some(Item::Int(v)) => json!(v),
                _ => json!(default),
            };
            let gamma = a.number("Gmm ").unwrap_or(1.0);
            cmd(
                "image.adjustments.levels",
                json!({"in_black": pair("Inpt", 0, 0), "in_white": pair("Inpt", 1, 255), "gamma_x100": whole(gamma * 100.0), "out_black": pair("Otpt", 0, 0), "out_white": pair("Otpt", 1, 255), "direct": true}),
            )
        }
        "ImgS" => {
            let (w, h) = (d.get("Wdth"), d.get("Hght"));
            match (w, h) {
                (Some(Item::Unit(u, w)), Some(Item::Unit(v, h))) if u == b"#Pxl" && v == b"#Pxl" => {
                    cmd("image.imageSize", json!({"width": whole(*w), "height": whole(*h)}))
                }
                (Some(Item::Unit(u, w)), None) if u == b"#Pxl" => {
                    cmd("image.imageSize", json!({"width": whole(*w), "height": {"int": format!("doc.height * {} / doc.width", w.round())}}))
                }
                (Some(Item::Unit(u, w)), h) if u == b"#Prc" => {
                    let h = h.and_then(|h| if let Item::Unit(_, h) = h { Some(*h) } else { None }).unwrap_or(*w);
                    cmd(
                        "image.imageSize",
                        json!({"width": {"int": format!("doc.width * {w} / 100")}, "height": {"int": format!("doc.height * {h} / 100")}}),
                    )
                }
                _ => None,
            }
        }
        "CnvS" => {
            let side = |key: &str, doc: &str| match d.get(key) {
                Some(Item::Unit(u, v)) if u == b"#Pxl" => Some(whole(*v)),
                Some(Item::Unit(u, v)) if u == b"#Prc" => Some(json!({"int": format!("{doc} * {v} / 100")})),
                None => Some(json!({"int": doc})),
                _ => None,
            };
            if d.bool("Rltv") == Some(true) {
                return None;
            }
            let at = |key: &str| match d.enumeration(key) {
                Some("Left" | "Top ") => 0,
                Some("Rght" | "Bttm") => 2,
                _ => 1,
            };
            cmd(
                "image.canvasSize",
                json!({"width": side("Wdth", "doc.width")?, "height": side("Hght", "doc.height")?, "ax": at("Hrzn"), "ay": at("Vrtc")}),
            )
        }
        "Rtte" if target(d).0 == "Dcmn" || d.get("null").is_none() => match n("Angl")?.rem_euclid(360.0).round() as i32 {
            90 => cmd("image.imageRotation.90CW", json!({})),
            270 => cmd("image.imageRotation.90CCW", json!({})),
            180 => cmd("image.imageRotation.180", json!({})),
            _ => None,
        },
        "Flip" if target(d).0 == "Dcmn" => match d.enumeration("Axis")? {
            "Hrzn" => cmd("image.imageRotation.flipHorizontal", json!({})),
            "Vrtc" => cmd("image.imageRotation.flipVertical", json!({})),
            _ => None,
        },
        "CnvM" => {
            if let Some(bits) = n("Dpth") {
                return cmd(&format!("image.mode.{}BitsPerChannel", bits as i64), json!({}));
            }
            let class = match d.get("T   ")? {
                Item::Class(_, id) => id.as_str(),
                Item::Descriptor(x) => x.class.as_str(),
                _ => return None,
            };
            cmd(MODES.iter().find(|m| m.1 == class)?.0, json!({}))
        }
        "setd" => {
            let (class, what) = target(d);
            if what == "fsel" {
                return match (d.enumeration("T   "), d.get("T   ")) {
                    (Some("None"), _) => cmd("select.deselect", json!({})),
                    (Some("Al  "), _) => cmd("select.all", json!({})),
                    (_, Some(Item::Descriptor(r))) if r.class == "Rctn" => {
                        let v = |k: &str| match r.get(k) {
                            Some(Item::Unit(u, v)) if u == b"#Pxl" => Some(v.round()),
                            _ => None,
                        };
                        let (l, t, rr, b) = (v("Left")?, v("Top ")?, v("Rght")?, v("Btom")?);
                        cmd("select.rect", json!({"x": whole(l), "y": whole(t), "w": whole(rr - l), "h": whole(b - t)}))
                    }
                    _ => None,
                };
            }
            let to = d.descriptor("T   ")?;
            if class != "Lyr " || to.items.len() != 1 {
                return None;
            }
            if let Some(o) = to.number("Opct") {
                return cmd("layer.setOpacity", json!({"opacity": whole(o * 255.0 / 100.0)}));
            }
            if let Some(name) = to.text("Nm  ") {
                return cmd("file.scripts.renameLayers", json!({"scope": "active", "pattern": name.replace('{', "{{").replace('}', "}}")}));
            }
            let mode = to.enumeration("Md  ")?;
            let hit = blend::BLEND_MODES.iter().find(|m| m.2 == mode.as_bytes() || long_mode(m.1).is_some_and(|l| l == mode))?;
            cmd("layer.setBlendMode", json!({"mode": hit.0.to_u8()}))
        }
        "Mk  " if target(d).0 == "Lyr " && d.items.len() == 1 => cmd("layer.new.layer", json!({})),
        "Dplc" if target(d) == ("Lyr ".into(), "Trgt".into()) => cmd("layer.duplicateLayer", json!({})),
        "Dlt " if target(d) == ("Lyr ".into(), "Trgt".into()) => cmd("layer.delete.layer", json!({})),
        "Stop" => Some(Step::new(StepKind::Stop {
            message: d.text("Msge").unwrap_or_default().to_string(),
            allow_continue: d.bool("Cntn").unwrap_or(false),
        })),
        "Ply " => {
            let Some(Item::Reference(r)) = d.get("null") else { return None };
            let find = |class: &str| {
                r.iter().find_map(|i| if let RefItem::Name { class: c, value, .. } = i { (c.as_str() == class).then(|| value.clone()) } else { None })
            };
            let mut p = json!({"name": find("Actn")?});
            if let Some(set) = find("ASet") {
                p["set"] = json!(set);
            }
            cmd(ID_PLAY, p)
        }
        _ => None,
    }
}

/// The names of blend modes in descriptors.
fn long_mode(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().replace([' ', '-'], "").as_str() {
        "normal" => "Nrml",
        "dissolve" => "Dslv",
        "darken" => "Drkn",
        "multiply" => "Mltp",
        "colorburn" => "CBrn",
        "linearburn" => "linearBurn",
        "darkercolor" => "darkerColor",
        "lighten" => "Lghn",
        "screen" => "Scrn",
        "colordodge" => "CDdg",
        "lineardodge" | "lineardodge(add)" => "linearDodge",
        "lightercolor" => "lighterColor",
        "overlay" => "Ovrl",
        "softlight" => "SftL",
        "hardlight" => "HrdL",
        "vividlight" => "vividLight",
        "linearlight" => "linearLight",
        "pinlight" => "pinLight",
        "hardmix" => "hardMix",
        "difference" => "Dfrn",
        "exclusion" => "Xclu",
        "subtract" => "blendSubtraction",
        "divide" => "blendDivide",
        "hue" => "H   ",
        "saturation" => "Strt",
        "color" => "Clr ",
        "luminosity" => "Lmns",
        _ => return None,
    })
}

/// The event with the same effect as a step.
fn event_of(s: &Step) -> Option<EventStep> {
    let make = |code: &str, name: &str, d: Option<Descriptor>| {
        let mut data = Vec::new();
        if let Some(d) = d {
            d.write(&mut data);
        }
        Some(EventStep { name: name.into(), code: code.into(), descriptor: data })
    };
    let (id, p) = match &s.kind {
        StepKind::Event(e) => return Some((**e).clone()),
        StepKind::Stop { message, allow_continue } => {
            return make(
                "Stop",
                "Stop",
                Some(Descriptor::new("null").with("Msge", Item::Text(message.clone())).with("Cntn", Item::Bool(*allow_continue))),
            );
        }
        StepKind::Command { id, params } => (id.as_str(), params),
        _ => return None,
    };
    // A value from an expression has no form in Photoshop.
    if super::scope::has_expression(p) {
        return None;
    }
    let n = |key: &str| p.get(key).and_then(Value::as_f64);
    let int = |key: &str, default: f64| Item::Int(n(key).unwrap_or(default).round().clamp(-1.0e9, 1.0e9) as i32);
    let px = |v: f64| Item::Unit(*b"#Pxl", v);
    let null = || Descriptor::new("null");
    let layer = || Item::Reference(vec![RefItem::Enum { name: String::new(), class: "Lyr ".into(), kind: "Ordn".into(), value: "Trgt".into() }]);
    let document = || Item::Reference(vec![RefItem::Enum { name: String::new(), class: "Dcmn".into(), kind: "Ordn".into(), value: "Frst".into() }]);
    let selection = || Item::Reference(vec![RefItem::Property { name: String::new(), class: "Chnl".into(), key: "fsel".into() }]);
    if let Some(x) = PLAIN.iter().chain(DIRECT).find(|x| x.0 == id) {
        return make(x.1, x.2, None);
    }
    if let Some(x) = ONE_NUMBER.iter().find(|x| x.0 == id) {
        let v = n(x.1)?;
        return make(x.2, x.5, Some(Descriptor::new(x.2).with(x.3, if x.4 == b"int " { Item::Int(v as i32) } else { Item::Unit(*x.4, v) })));
    }
    if let Some(m) = MODES.iter().find(|m| m.0 == id) {
        return make("CnvM", "Convert Mode", Some(null().with("T   ", Item::Class(String::new(), m.1.into()))));
    }
    match id {
        "filter.sharpen.unsharpMask" => make(
            "UnsM",
            "Unsharp Mask",
            Some(
                Descriptor::new("UnsM")
                    .with("Amnt", Item::Unit(*b"#Prc", n("amount")?))
                    .with("Rds ", px(n("radius")?))
                    .with("Thsh", int("threshold", 0.0)),
            ),
        ),
        "filter.blur.motionBlur" => {
            make("MtnB", "Motion Blur", Some(Descriptor::new("MtnB").with("Angl", int("angle", 0.0)).with("Dstn", px(n("distance")?))))
        }
        "filter.noise.addNoise" => make(
            "AdNs",
            "Add Noise",
            Some(
                Descriptor::new("AdNs")
                    .with("Dstr", Item::Enum("Dstr".into(), "Unfr".into()))
                    .with("Nose", Item::Unit(*b"#Prc", n("amount")?))
                    .with("Mnch", Item::Bool(p.get("mono").and_then(Value::as_bool).unwrap_or(false))),
            ),
        ),
        "image.adjustments.threshold" => make("Thrs", "Threshold", Some(null().with("Lvl ", int("level", 128.0)))),
        "image.adjustments.posterize" => make("Pstr", "Posterize", Some(null().with("Lvls", int("levels", 4.0)))),
        "image.adjustments.brightnessContrast" => make(
            "BrgC",
            "Brightness/Contrast",
            Some(null().with("Brgh", int("brightness", 0.0)).with("Cntr", int("contrast", 0.0)).with("useLegacy", Item::Bool(false))),
        ),
        "image.adjustments.vibrance" => {
            make("vibrance", "Vibrance", Some(null().with("vibrance", int("vibrance", 0.0)).with("Strt", int("saturation", 0.0))))
        }
        "image.adjustments.hueSaturation" => {
            let a = Descriptor::new("Hst2").with("H   ", int("hue", 0.0)).with("Strt", int("saturation", 0.0)).with("Lght", int("lightness", 0.0));
            make(
                "HStr",
                "Hue/Saturation",
                Some(
                    null()
                        .with("Clrz", Item::Bool(p.get("colorize").and_then(Value::as_bool).unwrap_or(false)))
                        .with("Adjs", Item::List(vec![Item::Descriptor(a)])),
                ),
            )
        }
        "image.autoTone" => make("Lvls", "Levels", Some(null().with("Auto", Item::Bool(true)))),
        "image.adjustments.autoContrast" => make("Lvls", "Levels", Some(null().with("AuCo", Item::Bool(true)))),
        "image.adjustments.levels" => {
            let a = Descriptor::new("LvlA")
                .with(
                    "Chnl",
                    Item::Reference(vec![RefItem::Enum { name: String::new(), class: "Chnl".into(), kind: "Chnl".into(), value: "Cmps".into() }]),
                )
                .with("Inpt", Item::List(vec![int("in_black", 0.0), int("in_white", 255.0)]))
                .with("Gmm ", Item::Double(n("gamma_x100").unwrap_or(100.0) / 100.0))
                .with("Otpt", Item::List(vec![int("out_black", 0.0), int("out_white", 255.0)]));
            make("Lvls", "Levels", Some(null().with("Adjs", Item::List(vec![Item::Descriptor(a)]))))
        }
        "image.imageSize" => make(
            "ImgS",
            "Image Size",
            Some(null().with("Wdth", px(n("width")?)).with("Hght", px(n("height")?)).with("Intr", Item::Enum("Intp".into(), "Bcbc".into()))),
        ),
        "image.canvasSize" => {
            let at = |key: &str, names: [&str; 3]| names[(n(key).unwrap_or(1.0).clamp(0.0, 2.0)) as usize].to_string();
            let d = null()
                .with("Wdth", px(n("width")?))
                .with("Hght", px(n("height")?))
                .with("Hrzn", Item::Enum("HrzL".into(), at("ax", ["Left", "Cntr", "Rght"])))
                .with("Vrtc", Item::Enum("VrtL".into(), at("ay", ["Top ", "Cntr", "Bttm"])));
            make("CnvS", "Canvas Size", Some(d))
        }
        "image.imageRotation.90CW" | "image.imageRotation.90CCW" | "image.imageRotation.180" => {
            let angle = if id.ends_with("CCW") {
                -90.0
            } else if id.ends_with("CW") {
                90.0
            } else {
                180.0
            };
            make("Rtte", "Rotate", Some(null().with("null", document()).with("Angl", Item::Unit(*b"#Ang", angle))))
        }
        "image.imageRotation.flipHorizontal" | "image.imageRotation.flipVertical" => {
            let axis = if id.ends_with("Horizontal") { "Hrzn" } else { "Vrtc" };
            make("Flip", "Flip", Some(null().with("null", document()).with("Axis", Item::Enum("Ornt".into(), axis.into()))))
        }
        "image.mode.8BitsPerChannel" | "image.mode.16BitsPerChannel" | "image.mode.32BitsPerChannel" => {
            let bits = id.trim_start_matches("image.mode.").trim_end_matches("BitsPerChannel").parse().ok()?;
            make("CnvM", "Convert Mode", Some(null().with("Dpth", Item::Int(bits))))
        }
        "select.all" => make("setd", "Set", Some(null().with("null", selection()).with("T   ", Item::Enum("Ordn".into(), "Al  ".into())))),
        "select.deselect" => make("setd", "Set", Some(null().with("null", selection()).with("T   ", Item::Enum("Ordn".into(), "None".into())))),
        "select.rect" => {
            let (x, y) = (n("x")?, n("y")?);
            let r = Descriptor::new("Rctn").with("Top ", px(y)).with("Left", px(x)).with("Btom", px(y + n("h")?)).with("Rght", px(x + n("w")?));
            make("setd", "Set", Some(null().with("null", selection()).with("T   ", Item::Descriptor(r))))
        }
        "layer.setOpacity" => {
            make(
                "setd",
                "Set",
                Some(null().with("null", layer()).with(
                    "T   ",
                    Item::Descriptor(Descriptor::new("Lyr ").with("Opct", Item::Unit(*b"#Prc", (n("opacity")? * 100.0 / 255.0).round()))),
                )),
            )
        }
        "layer.setBlendMode" => {
            let mode = crate::rt_core::color::BlendMode::from_u8(n("mode")? as u8);
            let key = long_mode(blend::name(mode))?;
            make(
                "setd",
                "Set",
                Some(
                    null()
                        .with("null", layer())
                        .with("T   ", Item::Descriptor(Descriptor::new("Lyr ").with("Md  ", Item::Enum("BlnM".into(), key.into())))),
                ),
            )
        }
        "layer.new.layer" => {
            make("Mk  ", "Make", Some(null().with("null", Item::Reference(vec![RefItem::Class { name: String::new(), class: "Lyr ".into() }]))))
        }
        "layer.duplicateLayer" => make("Dplc", "Duplicate", Some(null().with("null", layer()))),
        "layer.delete.layer" => make("Dlt ", "Delete", Some(null().with("null", layer()))),
        ID_PLAY => {
            let named = |class: &str, value: &Value| RefItem::Name {
                name: String::new(),
                class: class.into(),
                value: value.as_str().unwrap_or_default().into(),
            };
            let mut r = vec![named("Actn", p.get("name")?)];
            if let Some(set) = p.get("set") {
                r.push(named("ASet", set));
            }
            make("Ply ", "Play", Some(null().with("null", Item::Reference(r))))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ActionSet {
        let c = |id: &str, p: Value| Step::command(id, p);
        let mut off = c("image.adjustments.threshold", json!({"level": 99, "direct": true}));
        off.enabled = false;
        let mut dialog = c("filter.blur.gaussianBlur", json!({"radius": 7}));
        dialog.dialog = true;
        let steps = vec![
            c("select.all", json!({})),
            c("edit.copyMerged", json!({})),
            c("edit.paste", json!({})),
            dialog,
            off,
            c("layer.setOpacity", json!({"opacity": 128})),
            c("layer.setBlendMode", json!({"mode": 9})),
            c(
                "image.adjustments.levels",
                json!({"in_black": 10, "in_white": 240, "gamma_x100": 120, "out_black": 5, "out_white": 250, "direct": true}),
            ),
            c("image.canvasSize", json!({"width": 640, "height": 480, "ax": 0, "ay": 2})),
            c("image.imageRotation.90CCW", json!({})),
            c("image.mode.16BitsPerChannel", json!({})),
            c("select.rect", json!({"x": 3, "y": 4, "w": 50, "h": 60})),
            Step::new(StepKind::Stop { message: "Prüfen 日本".into(), allow_continue: true }),
            c(ID_PLAY, json!({"name": "Other", "set": "Set"})),
            Step::new(StepKind::Event(Arc::new(EventStep { name: "Lens Flare".into(), code: "LnsF".into(), descriptor: Vec::new() }))),
        ];
        let a = Action { key: FunctionKey::parse("Shift+F5").ok(), color: 3, ..Action::new("Größe 1", steps) };
        ActionSet { name: "Mein Set".into(), actions: vec![a, Action::new("Empty", vec![])] }
    }

    #[test]
    fn a_set_reads_back_with_all_steps() {
        let set = sample();
        let (bytes, notes) = write(&set).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let (lib, notes) = read(&bytes).unwrap();
        assert_eq!(lib.sets, vec![set]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("Lens Flare"));
        // A second pass gives the same bytes.
        assert_eq!(write(&lib.sets[0]).unwrap().0, bytes);
    }

    #[test]
    fn steps_without_an_event_are_reported() {
        let steps = vec![
            Step::command("filter.plugin.ortonGlow", json!({})),
            Step::command("image.imageSize", json!({"width": {"int": "doc.width / 2"}, "height": 5})),
        ];
        let (bytes, notes) = write(&ActionSet { name: "S".into(), actions: vec![Action::new("A", steps)] }).unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(read(&bytes).unwrap().0.sets[0].actions[0].steps.len(), 0);
    }

    #[test]
    fn damaged_files_give_an_error_and_no_panic() {
        let bytes = write(&sample()).unwrap().0;
        for n in 0..bytes.len() {
            assert!(read(&bytes[..n]).is_err(), "{n} bytes");
        }
        for i in 0..bytes.len() {
            for bit in [0x01, 0x80, 0xff] {
                let mut b = bytes.clone();
                b[i] ^= bit;
                let _ = read(&b);
            }
        }
        assert!(read(&[0, 0, 0, 12, 0, 0]).unwrap_err().contains("version 12"));
    }
}
