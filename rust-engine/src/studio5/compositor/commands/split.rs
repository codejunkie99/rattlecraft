//! "Create Layers": each effect of a layer style becomes a layer of its own.

use super::*;
use crate::studio5::compositor::composite_output;
use crate::studio5::deep;

#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Below the layer: shadows and the outer glow.
    Below,
    /// Clipped to the layer.
    Clipped,
    /// Above the layer: strokes, and a relief that also covers the area around the layer.
    Above,
}

/// One new layer, with a style that draws only its effect with full opacity.
struct Part {
    name: &'static str,
    blend: BlendMode,
    opacity: f32,
    place: Place,
    style: LayerStyle,
}

/// The effects in the order in which the compositor draws them.
fn parts(st: &LayerStyle) -> Vec<Part> {
    use BlendMode::Normal;
    let mut out = Vec::new();
    let mut add = |name, blend, opacity, place, set: &dyn Fn(&mut LayerStyle)| {
        let mut style = LayerStyle { enabled: true, ..LayerStyle::default() };
        set(&mut style);
        out.push(Part { name, blend, opacity, place, style });
    };
    for x in st.drop_shadows.iter().filter(|x| x.enabled) {
        let one = Shadow { blend: Normal, opacity: 1.0, ..x.clone() };
        add("Drop Shadow", x.blend, x.opacity, Place::Below, &|o| o.drop_shadows.push(one.clone()));
    }
    if let Some(x) = st.outer_glow.as_ref().filter(|x| x.enabled) {
        let one = Glow { blend: Normal, opacity: 1.0, ..x.clone() };
        add("Outer Glow", x.blend, x.opacity, Place::Below, &|o| o.outer_glow = Some(one.clone()));
    }
    for x in st.overlays.iter().filter(|x| x.enabled) {
        let name = match x.fill {
            EffectFill::Color(_) => "Color Fill",
            EffectFill::Gradient(_) => "Gradient Fill",
            EffectFill::Pattern(_) => "Pattern Fill",
        };
        let one = Overlay { blend: Normal, opacity: 1.0, ..x.clone() };
        add(name, x.blend, x.opacity, Place::Clipped, &|o| o.overlays.push(one.clone()));
    }
    if let Some(x) = st.satin.as_ref().filter(|x| x.enabled) {
        let one = Satin { blend: Normal, opacity: 1.0, ..x.clone() };
        add("Satin", x.blend, x.opacity, Place::Clipped, &|o| o.satin = Some(one.clone()));
    }
    if let Some(x) = st.inner_glow.as_ref().filter(|x| x.enabled) {
        let one = Glow { blend: Normal, opacity: 1.0, ..x.clone() };
        add("Inner Glow", x.blend, x.opacity, Place::Clipped, &|o| o.inner_glow = Some(one.clone()));
    }
    for x in st.inner_shadows.iter().filter(|x| x.enabled) {
        let one = Shadow { blend: Normal, opacity: 1.0, ..x.clone() };
        add("Inner Shadow", x.blend, x.opacity, Place::Clipped, &|o| o.inner_shadows.push(one.clone()));
    }
    for x in st.strokes.iter().filter(|x| x.enabled) {
        let one = Stroke { blend: Normal, opacity: 1.0, ..x.clone() };
        add("Stroke", x.blend, x.opacity, Place::Above, &|o| o.strokes.push(one.clone()));
    }
    if let Some(x) = st.bevel.as_ref().filter(|x| x.enabled) {
        let place = if x.style == BevelStyle::InnerBevel { Place::Clipped } else { Place::Above };
        // The shape of a Stroke Emboss is the stroke, so the style must have a stroke that the
        // compositor draws. With this opacity, its color is not visible.
        let strokes: Vec<Stroke> = if x.style == BevelStyle::StrokeEmboss {
            st.strokes.iter().map(|q| Stroke { opacity: 1e-6, ..q.clone() }).collect()
        } else {
            Vec::new()
        };
        for (name, blend, opacity, light) in [
            ("Highlights", x.highlight_blend, x.highlight_opacity, 1.0),
            ("Shadows", x.shadow_blend, x.shadow_opacity, 0.0),
        ] {
            let one = Bevel {
                highlight_blend: Normal,
                shadow_blend: Normal,
                highlight_opacity: light,
                shadow_opacity: 1.0 - light,
                ..x.clone()
            };
            add(name, blend, opacity, place, &|o| {
                o.bevel = Some(one.clone());
                o.strokes = strokes.clone();
            });
        }
    }
    out
}

pub(super) fn create_layers(s: &mut StudioSession, id: u32) -> Res {
    not_locked(s, &[id])?;
    if matches!(s.doc.layers[index(s, id)?].kind, LayerKind::Group | LayerKind::Adjustment) {
        return Err("Select a layer with pixels, a fill layer or a type layer".into());
    }
    let (st, o) = style_of(s, id);
    let list = parts(&st);
    if !st.enabled || list.is_empty() {
        return Err("The layer has no effects".into());
    }
    let before = composite_output(s);
    let new = matting::step(s, "Create Layers", |s| split(s, id, st, o, list))?;
    let after = composite_output(s);
    // Some combinations of blend modes and opacity have no equal set of layers.
    let difference = before.data.iter().zip(&after.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    Ok(json!({"ok": true, "layer": id, "layers": new, "difference": difference}))
}

fn split(s: &mut StudioSession, id: u32, st: LayerStyle, o: BlendOptions, list: Vec<Part>) -> Result<Vec<u32>, String> {
    let base = s.doc.layers[index(s, id)?].clone();
    // A copy of the layer without its content draws one effect at a time.
    let ghost_id = s.doc.next_layer_id;
    s.doc.next_layer_id += 1;
    copy_data(s, id, ghost_id);
    let mut ghost = base.clone_layer(ghost_id);
    (ghost.fill_opacity, ghost.opacity, ghost.blend, ghost.parent_id) = (0, 255, BlendMode::Normal, 0);
    (ghost.flags.visible, ghost.flags.clipped) = (true, false);
    let mut doc = s.doc.clone_doc();
    doc.layers = vec![ghost];
    let options = BlendOptions {
        knockout: Knockout::None,
        channels: [true; 3],
        blend_interior_as_group: false,
        stroke_overprint: true,
        ..o.clone()
    };
    s.v5.compositor.options.insert(ghost_id, options);
    let draw = |s: &mut StudioSession, style: LayerStyle| {
        s.v5.compositor.styles.insert(ghost_id, style);
        render::deep(s, &doc)
    };
    let full = overlay(EffectFill::Color([0; 3]));
    let shape = draw(s, LayerStyle { enabled: true, overlays: vec![full], ..LayerStyle::default() });
    let mut images = Vec::new();
    for p in &list {
        let mut d = draw(s, p.style.clone());
        if p.place == Place::Clipped && !base.flags.clipped {
            // The base multiplies a clipped layer with its shape again.
            for (q, m) in Arc::make_mut(&mut d.rgba).chunks_exact_mut(4).zip(shape.rgba.chunks_exact(4)) {
                q[3] = if m[3] > 0.0 { (q[3] / m[3]).min(1.0) } else { 0.0 };
            }
        }
        images.push(d);
    }
    delete(s, &[ghost_id]);

    // The layer keeps its blending options and loses its effects.
    let mut o = o;
    if !base.flags.clipped && list.iter().any(|p| p.place == Place::Clipped) {
        o.blend_clipped_as_group = o.blend_interior_as_group;
    }
    o.texture = None;
    s.ext_styles.remove(&id);
    let i = index(s, id)?;
    s.doc.layers[i].effects = LayerEffects::none();
    store_style(s, id, LayerStyle { enabled: true, blend_if: st.blend_if, ..LayerStyle::default() }, o);

    let mut new = Vec::new();
    let mut below = i;
    let mut above = i + 1;
    if !base.flags.clipped {
        // The new layers go above the layers that are already clipped to this layer.
        let parents = scene::parents(&s.doc);
        let siblings = (i + 1..parents.len()).filter(|k| parents[*k] == parents[i]);
        above = siblings.take_while(|k| s.doc.layers[*k].flags.clipped).last().map_or(i + 1, |k| k + 1);
    }
    let order = |p: &Part| match p.place {
        Place::Below => 0,
        Place::Clipped => 1,
        Place::Above => 2,
    };
    let mut all: Vec<(Part, DeepBuffer)> = list.into_iter().zip(images).collect();
    all.sort_by_key(|x| order(&x.0));
    for (p, d) in all {
        let new_id = s.doc.next_layer_id;
        s.doc.next_layer_id += 1;
        let name = format!("{}'s {}", String::from_utf8_lossy(&base.name), p.name);
        let mut l = Layer::new_raster(new_id, name.as_bytes(), s.doc.w, s.doc.h, Rgba8::transparent());
        let clipped = p.place == Place::Clipped || base.flags.clipped;
        // The opacity of the layer applies to its effects. The base applies it to clipped layers.
        let part = if clipped && !base.flags.clipped { 1.0 } else { base.opacity as f32 / 255.0 };
        (l.parent_id, l.blend, l.opacity) = (base.parent_id, p.blend, (p.opacity * part * 255.0).round() as u8);
        (l.flags.clipped, l.flags.visible) = (clipped, base.flags.visible);
        let at = if p.place == Place::Below { below } else { above };
        s.doc.layers.insert(at, l);
        below += (p.place == Place::Below) as usize;
        above += 1;
        deep::store(s, new_id, d)?;
        new.push(new_id);
    }
    activate(s, id);
    Ok(new)
}
