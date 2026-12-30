//! Spec pins (Req 54.6): annotations of the document with their place on the canvas.
//! Editing them is done by the `lamina-doc` annotation commands; this module only reads.

use lamina_scene::{Annotation, AnnotationKind, AnnotationStatus, DocumentModel, NodeId};

use crate::geom::{world_rect, Resolved};

/// An annotation with its world-space pin position.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationPin {
    pub id: u64,
    pub anchor: NodeId,
    pub kind: AnnotationKind,
    pub text: String,
    pub status: AnnotationStatus,
    /// World position of the pin: the anchor's top-left corner plus the pin offset.
    pub x: f64,
    pub y: f64,
}

fn pin_of(resolved: &Resolved, a: &Annotation) -> Option<AnnotationPin> {
    let rect = world_rect(&resolved.graph, a.anchor)?;
    Some(AnnotationPin {
        id: a.id.0,
        anchor: a.anchor,
        kind: a.kind,
        text: a.text.clone(),
        status: a.status,
        x: rect.x0 + a.offset.0,
        y: rect.y0 + a.offset.1,
    })
}

/// Pins anchored to `root` or to any node below it, in document order.
pub fn pins_in(model: &DocumentModel, resolved: &Resolved, root: NodeId) -> Vec<AnnotationPin> {
    model
        .annotations
        .iter()
        .filter(|a| model.graph.is_ancestor_or_self(root, a.anchor))
        .filter_map(|a| pin_of(resolved, a))
        .collect()
}

/// Every pin of the document.
pub fn all_pins(model: &DocumentModel, resolved: &Resolved) -> Vec<AnnotationPin> {
    model.annotations.iter().filter_map(|a| pin_of(resolved, a)).collect()
}
