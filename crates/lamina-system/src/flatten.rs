//! A drawable copy of a document for exporters.
//!
//! Exporters draw plain nodes. This module applies token bindings (see
//! [`BindingResolver::bound_graph`]) and then replaces every Instance with a Group that holds the
//! resolved instance tree from [`resolve_instance`], so variants, properties, slot fills and
//! overrides show up in the output.

use lamina_scene::{DocumentModel, NodeId, NodeKind, SceneGraph};

use crate::bindings::BindingResolver;
use crate::component::RNode;
use crate::instance::resolve_instance;

/// Insert the children of `r` under `parent`, depth first.
fn graft(g: &mut SceneGraph, parent: NodeId, r: &RNode) {
    for c in &r.children {
        let mut n = c.node.clone();
        n.parent = None;
        n.children.clear();
        let at = g.get(parent).map_or(0, |p| p.children.len());
        if let Ok(id) = g.insert(parent, at, n) {
            graft(g, id, c);
        }
    }
}

/// Returns a copy of `model` ready to draw, or `None` when it has no bindings and no Instances
/// (the original is already drawable). Instances that fail to resolve (for example a cycle)
/// become empty Groups.
pub fn flatten_for_export(model: &DocumentModel) -> Option<DocumentModel> {
    let has_instance = model.graph.iter().any(|n| matches!(n.kind, NodeKind::Instance { .. }));
    let (bound, _errors) = BindingResolver::new().bound_graph(model);
    if !has_instance && bound.is_none() {
        return None;
    }
    let mut out = model.clone();
    if let Some(g) = bound {
        out.graph = g;
    }
    // Resolve against the bound graph before any node is changed.
    let ids: Vec<NodeId> = out
        .graph
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Instance { .. }))
        .map(|n| n.id)
        .collect();
    let resolved: Vec<(NodeId, Option<RNode>)> =
        ids.iter().map(|id| (*id, resolve_instance(&out.graph, *id).ok())).collect();
    for (id, tree) in resolved {
        if let Some(n) = out.graph.get_mut(id) {
            n.kind = NodeKind::Group;
        }
        if let Some(t) = tree {
            graft(&mut out.graph, id, &t);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;

    #[test]
    fn plain_document_is_not_copied() {
        assert!(flatten_for_export(&DocumentModel::new()).is_none());
    }

    #[test]
    fn instance_becomes_group_with_component_content() {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::new("A", NodeKind::Artboard { size: Size::new(100.0, 100.0) })).unwrap();
        let comp = m
            .graph
            .insert(
                ab,
                0,
                Node::new(
                    "Btn",
                    NodeKind::Component { variants: Default::default(), props: Vec::new(), slots: Vec::new() },
                ),
            )
            .unwrap();
        m.graph.insert(comp, 0, Node::group("body")).unwrap();
        let inst = m
            .graph
            .insert(
                ab,
                0,
                Node::new(
                    "i",
                    NodeKind::Instance {
                        component: comp,
                        variant: Default::default(),
                        overrides: Vec::new(),
                        prop_values: Vec::new(),
                        slots: Vec::new(),
                    },
                ),
            )
            .unwrap();
        let flat = flatten_for_export(&m).expect("has an instance");
        let n = flat.graph.get(inst).unwrap();
        assert!(matches!(n.kind, NodeKind::Group));
        assert_eq!(n.children.len(), 1);
    }
}
