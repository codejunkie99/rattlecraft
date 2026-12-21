//! Artboards: groups with a rectangle and a background.

use serde::{Deserialize, Serialize};

use super::geom::{IRect, Tree};
use crate::rt_core::doc::{Document, LayerKind};
use crate::session::StudioSession;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Background {
    #[default]
    White,
    Black,
    Transparent,
    Custom([u8; 4]),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Artboard {
    /// The id of the group layer.
    pub layer_id: u32,
    pub rect: IRect,
    /// The offset of the group layer when `rect` was stored. Other code can move all layers of
    /// the document by the same distance, for example to crop it. The rectangle then moves
    /// with the group.
    pub anchor: (i32, i32),
    pub background: Background,
    pub preset: String,
}

/// The artboards whose group is in the document, with the present rectangles, in draw order.
pub fn live(session: &StudioSession, doc: &Document) -> Vec<Artboard> {
    let list = &session.v5.layout.content.artboards;
    if list.is_empty() {
        return Vec::new();
    }
    doc.layers.iter().filter(|l| l.kind == LayerKind::Group).filter_map(|l| {
        let mut a = list.iter().find(|a| a.layer_id == l.id)?.clone();
        a.rect = a.rect.translate(l.offset_x.saturating_sub(a.anchor.0), l.offset_y.saturating_sub(a.anchor.1));
        a.anchor = (l.offset_x, l.offset_y);
        Some(a)
    }).collect()
}

/// The rectangle of an artboard. `None` if the layer is not an artboard.
pub fn rect_of(session: &StudioSession, doc: &Document, id: u32) -> Option<IRect> {
    live(session, doc).iter().find(|a| a.layer_id == id).map(|a| a.rect)
}

pub fn required_rect(session: &StudioSession, id: u32) -> Result<IRect, String> {
    rect_of(session, &session.doc, id).ok_or_else(|| format!("The document has no artboard with the id {id}"))
}

/// The artboard that contains a layer, or the layer itself if it is an artboard.
pub fn artboard_of(session: &StudioSession, layer_id: u32) -> Option<u32> {
    let boards = live(session, &session.doc);
    let is_board = |id: &u32| boards.iter().any(|a| a.layer_id == *id);
    std::iter::once(layer_id).chain(Tree::new(&session.doc).ancestors(layer_id)).find(is_board)
}
