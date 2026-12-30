//! Production layers (Req 39): Dieline nodes carry the Cut, Crease, Perforation, Fold, Foil,
//! Emboss and Spot UV geometry of a packaging file. They show in the viewport but never belong
//! to normal artwork export.

use crate::{DielineTag, NodeId, NodeKind, SceneGraph};

/// The Dieline tag of `id` itself, if it is a Dieline node.
pub fn dieline_tag(g: &SceneGraph, id: NodeId) -> Option<DielineTag> {
    match g.get(id)?.kind {
        NodeKind::Dieline { tag } => Some(tag),
        _ => None,
    }
}

/// Whether `id` is a production layer: a Dieline node or anything inside one.
pub fn is_production_layer(g: &SceneGraph, id: NodeId) -> bool {
    production_tag(g, id).is_some()
}

/// The tag of the Dieline that is `id` or contains it.
pub fn production_tag(g: &SceneGraph, id: NodeId) -> Option<DielineTag> {
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = g.get(c)?;
        if let NodeKind::Dieline { tag } = n.kind {
            return Some(tag);
        }
        cur = n.parent;
    }
    None
}

/// All Dieline nodes with their tags, in id order.
pub fn dielines(g: &SceneGraph) -> Vec<(NodeId, DielineTag)> {
    g.iter()
        .filter_map(|n| match n.kind {
            NodeKind::Dieline { tag } => Some((n.id, tag)),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Node;
    use kurbo::Size;

    #[test]
    fn dieline_and_its_children_are_production_layers() {
        let mut g = SceneGraph::new();
        let ab = g.insert(g.root(), 0, Node::artboard("a", Size::new(10.0, 10.0))).unwrap();
        let art = g.insert(ab, 0, Node::vector_path("art", vec![])).unwrap();
        let d = g.insert(ab, 1, Node::new("die", NodeKind::Dieline { tag: DielineTag::Foil })).unwrap();
        let line = g.insert(d, 0, Node::vector_path("line", vec![])).unwrap();
        assert!(!is_production_layer(&g, art) && !is_production_layer(&g, ab));
        assert!(is_production_layer(&g, d) && is_production_layer(&g, line));
        assert_eq!(production_tag(&g, line), Some(DielineTag::Foil));
        assert_eq!(dielines(&g), vec![(d, DielineTag::Foil)]);
        assert_eq!(DielineTag::ALL.len(), 7);
        assert_eq!(DielineTag::SpotUv.name(), "Spot UV");
    }
}
