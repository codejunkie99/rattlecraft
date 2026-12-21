//! The commands of the photo area.

use serde_json::{Value, json};

use super::develop::{self, DevelopParams, RenderOptions};
use super::lens::LensProfile;
use crate::rt_core::color::BitDepth;
use crate::session::StudioSession;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::edit::edit_active;
use crate::studio5::params::Params;

/// True when the document stores linear light without an upper limit.
pub fn is_linear(session: &StudioSession) -> bool {
    matches!(session.bit_depth, BitDepth::F16 | BitDepth::F32)
}

/// The high-precision pixels of the active layer, when they fit to the 8-bit copy.
pub fn active_deep(session: &StudioSession) -> Option<(u32, DeepBuffer)> {
    let l = session.doc.layers.get(session.active_layer_idx())?;
    let d = session.v5.deep.layers.get(&l.id)?;
    let fits = d.w == l.pixels.w && d.h == l.pixels.h && d.rgba.len() == d.w as usize * d.h as usize * 4;
    fits.then(|| (l.id, d.clone()))
}

/// Changes the active layer in 8 bits and, when the document has them, in high precision.
///
/// `f` gets the deep pixels of the layer or `None`, and returns the 8-bit pixels and the new deep
/// pixels. The shared edit function checks the locks and blends the selection of the 8-bit copy.
pub fn edit_layer(
    session: &mut StudioSession,
    label: &str,
    f: impl FnOnce(&crate::rt_core::raster::Surface, Option<&DeepBuffer>) -> Result<(crate::rt_core::raster::Surface, Option<DeepBuffer>), String>,
) -> Result<(), String> {
    let deep = active_deep(session);
    let mut new_deep = None;
    edit_active(session, label, |s| {
        let (out, d) = f(s, deep.as_ref().map(|d| &d.1))?;
        new_deep = d;
        Ok(out)
    })?;
    let (Some((id, old)), Some(mut new)) = (deep, new_deep) else { return Ok(()) };
    if session.doc.has_selection
        && (old.w, old.h) == (new.w, new.h)
        && let Some(l) = session.doc.layers.get(session.active_layer_idx())
    {
        let (w, sel) = (new.w as usize, &session.doc.selection);
        let px = std::sync::Arc::make_mut(&mut new.rgba);
        for (i, (n, o)) in px.chunks_exact_mut(4).zip(old.rgba.chunks_exact(4)).enumerate() {
            let (x, y) = ((i % w) as i64 + l.offset_x as i64, (i / w) as i64 + l.offset_y as i64);
            let inside = x >= 0 && y >= 0 && x < sel.w as i64 && y < sel.h as i64;
            let m = if inside { sel.get(x as u32, y as u32) as f32 / 255.0 } else { 0.0 };
            for (n, o) in n.iter_mut().zip(o) {
                *n = o + (*n - o) * m;
            }
        }
    }
    session.v5.deep.layers.insert(id, new);
    Ok(())
}

/// Finds the lens profile that the settings name.
fn profile(session: &StudioSession, name: &str) -> Result<Option<LensProfile>, String> {
    if name.is_empty() {
        return Ok(None);
    }
    session.v5.photo.lens_profiles.iter().find(|p| p.name == name).cloned().map(Some).ok_or_else(|| format!("Unknown lens profile `{name}`"))
}

/// `filter.cameraRaw`: applies the settings to the active layer.
pub fn camera_raw(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let (p, unknown) = DevelopParams::from_json(params)?;
    let lens = profile(session, &p.lens_profile)?;
    let has_settings = params.as_object().is_some_and(|m| !m.is_empty());
    if !has_settings {
        // Callers of the first version opened a dialog with an empty call.
        return Ok(json!({"ok": true, "ui_action": "cameraRaw", "changed": false, "presets": develop::presets::names()}));
    }
    let hdr = is_linear(session);
    let mut report = develop::Report::default();
    edit_layer(session, "Camera Raw Filter", |s, deep| {
        let o = RenderOptions { hdr: false, lens: lens.as_ref(), ..Default::default() };
        let Some(d) = deep else {
            let (out, r) = develop::develop_surface(s, &p, &o);
            report = r;
            return Ok((out, None));
        };
        let (out, r) = develop::develop_deep(d, &p, &RenderOptions { hdr, ..o });
        report = r;
        Ok((deep_to_surface(&out, hdr), Some(out)))
    })?;
    session.v5.photo.last_develop = p.clone();
    Ok(json!({
        "ok": true,
        "changed": !develop::is_identity(&p, &RenderOptions { lens: lens.as_ref(), ..Default::default() }),
        "settings": report.resolved.to_compact_json(),
        "uprightLines": report.lines,
        "unknownParameters": unknown,
    }))
}

/// The 8-bit copy of deep pixels.
pub fn deep_to_surface(d: &DeepBuffer, linear: bool) -> crate::rt_core::raster::Surface {
    use super::color::Transfer;
    use rayon::prelude::*;
    let t = Transfer::get();
    let mut s = crate::rt_core::raster::Surface::blank(d.w, d.h);
    if s.data.len() == d.rgba.len() {
        s.data.par_chunks_exact_mut(4).zip(d.rgba.par_chunks_exact(4)).with_min_len(4096).for_each(|(o, v)| {
            for k in 0..3 {
                let x = if linear { t.encode(v[k].min(1.0)) } else { v[k] };
                o[k] = (x * 255.0 + 0.5) as u8;
            }
            o[3] = (v[3] * 255.0 + 0.5) as u8;
        });
    }
    s
}

/// `photo.autoSettings`: finds the automatic values without a change of the image.
pub fn auto_settings(session: &StudioSession, params: &Value) -> Result<Value, String> {
    let (mut p, _) = DevelopParams::from_json(params)?;
    if p.neutral_point.is_none() && p.white_balance == Default::default() && !p.auto_tone {
        p.auto_tone = true;
        p.white_balance = develop::params::WhiteBalance::Auto;
    }
    let f = active_frame(session)?;
    let r = develop::auto::resolve(&p, &f, false);
    Ok(json!({"ok": true, "settings": r.to_compact_json()}))
}

/// The active layer in linear working light.
pub fn active_frame(session: &StudioSession) -> Result<develop::Frame, String> {
    if let Some((_, d)) = active_deep(session) {
        return Ok(develop::Frame::from_deep(&d, is_linear(session)));
    }
    let l = session.doc.layers.get(session.active_layer_idx()).filter(|l| l.has_pixels).ok_or("The active layer has no pixels")?;
    Ok(develop::Frame::from_surface(&l.pixels))
}

/// `filter.lensCorrection`: applies a lens profile or single values to the active layer.
pub fn lens_correction(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    let name = q.str_or("profile", "")?;
    let mut lens = profile(session, name)?.unwrap_or_default();
    let list = |key: &str, target: &mut [f64]| -> Result<(), String> {
        if let Some(a) = q.array(key)? {
            if a.len() > target.len() {
                return Err(format!("`{key}` can have {} values", target.len()));
            }
            for (t, v) in target.iter_mut().zip(a) {
                *t = v.as_f64().ok_or_else(|| format!("`{key}` must contain numbers"))?;
            }
        }
        Ok(())
    };
    list("distortion", &mut lens.distortion)?;
    list("tangential", &mut lens.tangential)?;
    list("vignette", &mut lens.vignette)?;
    list("caRed", &mut lens.ca_red)?;
    list("caBlue", &mut lens.ca_blue)?;
    if let Some(s) = q.str("projection")? {
        lens.projection =
            serde_json::from_value(json!(s)).map_err(|_| "`projection` must be rectilinear, equidistant, equisolid or stereographic")?;
    }
    lens.focal = q.f32("focal", lens.focal as f32, 0.1..=50.0)? as f64;
    lens.validate()?;
    let p = DevelopParams {
        remove_ca: q.bool("removeCa", false)?,
        fill_frame: q.bool("fillFrame", true)?,
        transform_vertical: q.f32("vertical", 0.0, -100.0..=100.0)?,
        transform_horizontal: q.f32("horizontal", 0.0, -100.0..=100.0)?,
        transform_rotate: q.f32("rotate", 0.0, -45.0..=45.0)?,
        lens_distortion: q.f32("removeDistortion", 0.0, -100.0..=100.0)?,
        lens_vignette: q.f32("removeVignette", 0.0, -100.0..=100.0)?,
        ..Default::default()
    };
    let bare = LensProfile { name: String::new(), focal: LensProfile::default().focal, ..lens.clone() };
    if bare == LensProfile::default() && (DevelopParams { fill_frame: false, ..p.clone() }).is_neutral() {
        return Err("Give a `profile` or at least one correction, for example `distortion` or `removeDistortion`".into());
    }
    let hdr = is_linear(session);
    edit_layer(session, "Lens Correction", |s, deep| {
        let o = RenderOptions { hdr: false, lens: Some(&lens), ..Default::default() };
        Ok(match deep {
            None => (develop::develop_surface(s, &p, &o).0, None),
            Some(d) => {
                let out = develop::develop_deep(d, &p, &RenderOptions { hdr, ..o }).0;
                (deep_to_surface(&out, hdr), Some(out))
            }
        })
    })?;
    if let Some(save) = q.str("saveAs")? {
        let named = LensProfile { name: save.trim().to_string(), ..lens.clone() };
        store_profile(session, named)?;
    }
    Ok(json!({"ok": true, "profile": lens, "profiles": session.v5.photo.lens_profiles.len()}))
}

fn store_profile(session: &mut StudioSession, p: LensProfile) -> Result<(), String> {
    p.validate()?;
    if p.name.is_empty() {
        return Err("A lens profile needs a name".into());
    }
    let list = &mut session.v5.photo.lens_profiles;
    if let Some(old) = list.iter_mut().find(|q| q.name == p.name) {
        *old = p;
    } else if list.len() >= 500 {
        return Err("The list can have 500 lens profiles".into());
    } else {
        list.push(p);
    }
    Ok(())
}

/// `photo.lensProfiles`: lists, adds, removes, imports and exports lens profiles.
pub fn lens_profiles(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    if let Some(v) = q.get("add") {
        let p: LensProfile = serde_json::from_value(v.clone()).map_err(|e| format!("`add`: {e}"))?;
        store_profile(session, p)?;
    }
    if let Some(name) = q.str("remove")? {
        let before = session.v5.photo.lens_profiles.len();
        session.v5.photo.lens_profiles.retain(|p| p.name != name);
        if session.v5.photo.lens_profiles.len() == before {
            return Err(format!("Unknown lens profile `{name}`"));
        }
    }
    if let Some(path) = q.str("import")? {
        let text = session.io.read_to_string(path)?;
        let list: Vec<LensProfile> = serde_json::from_str(&text).map_err(|e| format!("`import`: {e}"))?;
        for p in &list {
            p.validate()?;
        }
        for p in list {
            store_profile(session, p)?;
        }
    }
    let mut path = None;
    if let Some(p) = q.str("export")? {
        let p = if p.is_empty() { session.io.default_output("lens-profiles.json") } else { p.into() };
        let bytes = serde_json::to_vec_pretty(&session.v5.photo.lens_profiles).map_err(|e| e.to_string())?;
        path = Some(session.io.write(&p, &bytes)?.display().to_string());
    }
    Ok(json!({"ok": true, "count": session.v5.photo.lens_profiles.len(), "profiles": session.v5.photo.lens_profiles, "path": path}))
}
