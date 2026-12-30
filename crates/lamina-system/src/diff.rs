//! Visual diff between resolved trees (Req 43.7).

use lamina_scene::{Node, NodeId, SceneGraph, VariantSel};

use crate::component::{RNode, ResolveError};
use crate::instance::resolve_component;

/// A node as the diff sees it: everything except its identity and links.
fn visual(n: &Node) -> Node {
    let mut c = n.clone();
    c.id = NodeId::UNASSIGNED;
    c.parent = None;
    c.children.clear();
    c
}

fn walk(a: Option<&RNode>, b: Option<&RNode>, out: &mut Vec<String>) {
    match (a, b) {
        (Some(a), Some(b)) => {
            if visual(&a.node) != visual(&b.node) {
                out.push(a.path.clone());
            }
            for ca in &a.children {
                walk(Some(ca), b.children.iter().find(|cb| cb.path == ca.path), out);
            }
            for cb in b.children.iter().filter(|cb| !a.children.iter().any(|ca| ca.path == cb.path)) {
                walk(None, Some(cb), out);
            }
        }
        // A node that exists on one side only is reported once, at its root.
        (Some(x), None) | (None, Some(x)) => out.push(x.path.clone()),
        (None, None) => {}
    }
}

/// Paths of nodes that differ between two resolved trees: changed in geometry or style, added or
/// removed. The root has the empty path. Identical trees give an empty list.
pub fn diff_trees(before: &RNode, after: &RNode) -> Vec<String> {
    let mut out = Vec::new();
    walk(Some(before), Some(after), &mut out);
    out
}

/// Diff a component before and after an edit, for one variant, as its instances would draw it.
pub fn diff_component(
    before: &SceneGraph,
    after: &SceneGraph,
    component: NodeId,
    variant: &VariantSel,
) -> Result<Vec<String>, ResolveError> {
    Ok(diff_trees(&resolve_component(before, component, variant)?, &resolve_component(after, component, variant)?))
}
