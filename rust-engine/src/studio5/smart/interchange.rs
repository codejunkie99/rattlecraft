//! Neutral descriptions of smart objects for other file formats. The PSD code maps them to
//! the blocks `SoLd` (placed layer), `lnk2` (embedded files) and to the filter effects.

use std::sync::Arc;

use super::filters::FilterStack;
use super::geom::{Quad, WarpMesh, check_quad, rect_quad};
use super::hash::surface_key;
use super::nested::{Context, file_type, layer_rect};
use super::render::Rendered;
use super::resample::SourceImage;
use super::source::{Link, LinkStatus, SmartSource, SourceData};
use super::{SmartObject, sync};
use crate::rt_core::doc::LayerKind;
use crate::rt_core::geom::MAX_DIM;
use crate::session::StudioSession;

#[derive(Clone, Debug)]
pub enum PlacedData {
    /// The bytes of the file.
    Embedded(Arc<Vec<u8>>),
    /// The path of a file outside the document.
    Linked(String),
}

/// One content. Several layers can use it.
#[derive(Clone, Debug)]
pub struct PlacedSource {
    /// A name in the form of a UUID.
    pub id: String,
    pub name: String,
    /// File type: the extension in lower case.
    pub ext: String,
    pub data: PlacedData,
    pub width: u32,
    pub height: u32,
}

/// One smart object layer.
#[derive(Clone, Debug)]
pub struct PlacedLayer {
    pub layer_id: u32,
    pub source: String,
    /// Top left, top right, bottom right, bottom left in document coordinates.
    pub quad: Quad,
    pub mesh: Option<WarpMesh>,
    pub filters: FilterStack,
    /// The original data of the placed layer, for example a descriptor.
    pub extra: Option<Arc<Vec<u8>>>,
}

/// All smart objects of a document in layer order, and their sources.
pub fn export(session: &mut StudioSession) -> Result<(Vec<PlacedSource>, Vec<PlacedLayer>), String> {
    sync(session);
    let state = &session.v5.smart;
    let mut layers = Vec::new();
    for l in &session.doc.layers {
        if let Some(o) = state.objects.get(&l.id) {
            layers.push(PlacedLayer {
                layer_id: l.id,
                source: o.source.clone(),
                quad: o.quad,
                mesh: o.mesh.clone(),
                filters: o.filters.clone(),
                extra: o.extra.clone(),
            });
        }
    }
    let mut sources = Vec::new();
    for s in state.sources.values() {
        let data = match s.link() {
            Some(l) => PlacedData::Linked(l.path.clone()),
            None => PlacedData::Embedded(s.file_bytes(&session.io, session.path.as_deref())?),
        };
        sources.push(PlacedSource { id: s.id.clone(), name: s.name.clone(), ext: s.ext.clone(), data, width: s.w, height: s.h });
    }
    Ok((sources, layers))
}

/// Adds the smart objects of an opened file. The layers exist already, and their pixels stay:
/// the file has the correct result, also for filters that this engine does not have. Returns
/// notes about data that this engine cannot use.
pub fn import(session: &mut StudioSession, sources: Vec<PlacedSource>, layers: Vec<PlacedLayer>) -> Result<Vec<String>, String> {
    let ctx = Context::of(session);
    let project = session.path.clone();
    let mut state = session.v5.smart.clone();
    let mut notes = Vec::new();
    for p in layers {
        let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == p.layer_id) else {
            notes.push(format!("The file has a smart object for the layer {}, which does not exist", p.layer_id));
            continue;
        };
        let Some(src) = sources.iter().find(|s| s.id == p.source) else {
            notes.push(format!("The content of the smart object {} is not in the file", p.layer_id));
            continue;
        };
        let (mut w, mut h) = (src.width.clamp(1, MAX_DIM), src.height.clamp(1, MAX_DIM));
        let mut quad = p.quad;
        let data = match &src.data {
            PlacedData::Embedded(b) => SourceData::File(b.clone()),
            PlacedData::Linked(path) => match Link::open(&ctx.io, path, project.as_deref()) {
                Ok((link, _)) => SourceData::Linked(link),
                Err(_) => SourceData::Linked(Link {
                    path: path.clone(),
                    relative: None,
                    key: 0,
                    len: 0,
                    status: LinkStatus::Missing,
                }),
            },
        };
        let mut source = SmartSource {
            id: src.id.clone(),
            name: src.name.clone(),
            ext: match &src.data {
                PlacedData::Embedded(b) => file_type(&src.name, b),
                PlacedData::Linked(_) => src.ext.clone(),
            },
            data,
            w,
            h,
            levels: 1,
            image: None,
            from_preview: false,
        };
        let loaded = source.load(&ctx, project.as_deref());
        if loaded.is_err() || check_quad(&quad).is_err() {
            // The engine cannot decode this type. The pixels of the layer are the content.
            let r = layer_rect(l);
            (w, h) = (r.w, r.h);
            quad = rect_quad(r.x as f64, r.y as f64, w as f64, h as f64);
            source.image = Some(Arc::new(SourceImage::new(l.pixels.clone_surface())));
            source.from_preview = true;
            notes.push(format!("\"{}\": the engine shows the saved pixels of this content", src.name));
        } else if let Ok(img) = &loaded {
            (w, h) = (img.w(), img.h());
        }
        (source.w, source.h) = (w, h);
        state.sources.entry(source.id.clone()).or_insert(source);
        let mut o = SmartObject::new(p.source, quad);
        o.mesh = p.mesh;
        o.filters = p.filters;
        o.extra = p.extra;
        o.rendered = Some(Rendered {
            // No content has this key, so the next change draws the object again.
            key: 0,
            x: l.offset_x,
            y: l.offset_y,
            w: l.pixels.w,
            h: l.pixels.h,
            pixels: surface_key(&l.pixels),
        });
        l.kind = LayerKind::SmartObject;
        state.objects.insert(p.layer_id, o);
    }
    session.v5.smart = state;
    Ok(notes)
}
