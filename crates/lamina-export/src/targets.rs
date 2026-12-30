//! What becomes a PDF page, and how the nodes below it are visited.
//!
//! The validator and the writer share this module so that they look at exactly the same nodes.

use lamina_layout::resolve_pages;
use lamina_scene::kurbo::{Affine, Size};
use lamina_scene::{DielineTag, DocumentModel, Node, NodeId, NodeKind};

/// Deepest nesting that is followed. Guards against instance cycles.
pub(crate) const MAX_DEPTH: usize = 64;

/// One output page: a document Page or, when there are none, an Artboard.
pub(crate) struct Target {
    pub size: Size,
    pub label: String,
    /// Top-level items with their transform in page coordinates, bottom first.
    pub items: Vec<(NodeId, Affine)>,
}

/// Pages from the layout resolver (Parent Page items included). Without Pages, one page per
/// Artboard in z-order.
pub(crate) fn targets(doc: &DocumentModel) -> Vec<Target> {
    let g = &doc.graph;
    let pages = resolve_pages(g);
    if !pages.is_empty() {
        return pages
            .into_iter()
            .map(|p| Target {
                size: p.content.size,
                label: p.label(),
                items: p.content.items.iter().filter(|i| i.visible).map(|i| (i.source, i.transform)).collect(),
            })
            .collect();
    }
    let Some(root) = g.get(g.root()) else { return Vec::new() };
    root.children
        .iter()
        .filter_map(|id| g.get(*id))
        .filter_map(|n| match &n.kind {
            NodeKind::Artboard { size } if n.visible => Some(Target {
                size: *size,
                label: n.name.clone(),
                items: n.children.iter().filter_map(|c| g.get(*c)).filter(|c| c.visible).map(|c| (c.id, c.transform)).collect(),
            }),
            _ => None,
        })
        .collect()
}

/// The nodes drawn inside `node`: its children, the master of an Instance, or the root of a
/// Symbol.
pub(crate) fn render_children(doc: &DocumentModel, node: &Node) -> Vec<NodeId> {
    match &node.kind {
        NodeKind::Instance { component, .. } => {
            doc.graph.get(*component).map(|c| c.children.clone()).unwrap_or_default()
        }
        NodeKind::SymbolInstance { symbol, .. } => {
            doc.symbols.iter().find(|s| s.id == *symbol).and_then(|s| s.root).into_iter().collect()
        }
        _ => node.children.clone(),
    }
}

/// Whether the node carries alt text or is marked decorative, which covers its descendants.
pub(crate) fn is_labelled(n: &Node) -> bool {
    n.a11y.decorative || n.a11y.alt.as_deref().is_some_and(|a| !a.trim().is_empty())
}

/// Calls `f` for every visible node that will be exported, with the Dieline tag it is inside
/// and whether an ancestor is labelled (see [`is_labelled`]).
pub(crate) fn walk(
    doc: &DocumentModel,
    target: &Target,
    include_dielines: bool,
    f: &mut dyn FnMut(&Node, Option<DielineTag>, bool),
) {
    for (id, _) in &target.items {
        visit(doc, *id, None, false, include_dielines, 0, f);
    }
}

fn visit(
    doc: &DocumentModel,
    id: NodeId,
    tag: Option<DielineTag>,
    covered: bool,
    include_dielines: bool,
    depth: usize,
    f: &mut dyn FnMut(&Node, Option<DielineTag>, bool),
) {
    let Some(node) = doc.graph.get(id) else { return };
    if !node.visible || depth > MAX_DEPTH {
        return;
    }
    let tag = match node.kind {
        NodeKind::Dieline { tag } => {
            if !include_dielines {
                return;
            }
            Some(tag)
        }
        _ => tag,
    };
    f(node, tag, covered);
    let covered = covered || is_labelled(node);
    for c in render_children(doc, node) {
        visit(doc, c, tag, covered, include_dielines, depth + 1, f);
    }
}
