//! SVG markup for a node (Req 54.4), written by `lamina-svg`.
//!
//! An Artboard is exported as it is. Any other node is copied with its descendants into a
//! scratch scene whose Artboard has the node's size, moved so the node's box starts at the
//! origin. The document is not touched. Masks that point into the rest of the document are
//! left out of the copy.

use std::collections::BTreeMap;

use lamina_scene::kurbo::{Affine, Size, Vec2};
use lamina_scene::{Node, NodeId, SceneGraph};
use lamina_svg::{export_artboard, SvgOptions};

use crate::geom::{world_rect, Resolved};
use crate::{InspectError, Result};

fn copy_subtree(src: &SceneGraph, id: NodeId, dst: &mut SceneGraph, parent: NodeId, ids: &mut BTreeMap<NodeId, NodeId>) -> Option<NodeId> {
    let mut n: Node = src.get(id)?.clone();
    let children = std::mem::take(&mut n.children);
    n.id = NodeId::UNASSIGNED;
    n.parent = None;
    n.mask = None;
    let at = dst.get(parent)?.children.len();
    let new = dst.insert(parent, at, n).ok()?;
    ids.insert(id, new);
    for c in children {
        copy_subtree(src, c, dst, new, ids);
    }
    Some(new)
}

/// SVG document for `id`.
pub fn node_svg(resolved: &Resolved, id: NodeId) -> Result<String> {
    let g = &resolved.graph;
    let node = g.get(id).ok_or(InspectError::MissingNode(id))?;
    let opts = SvgOptions::default();
    let unsupported = |e: lamina_svg::SvgError| InspectError::Unsupported(e.to_string());
    if matches!(node.kind, lamina_scene::NodeKind::Artboard { .. }) {
        return export_artboard(g, id, &opts).map_err(unsupported);
    }
    if node.kind.is_top_level() {
        return Err(InspectError::Unsupported("pages and sections have no SVG markup".into()));
    }
    let rect = world_rect(g, id).ok_or(InspectError::NoBounds(id))?;
    let mut scratch = SceneGraph::new();
    let root = scratch.root();
    let board = scratch
        .insert(root, 0, Node::artboard("inspect", Size::new(rect.width(), rect.height())))
        .map_err(|e| InspectError::Unsupported(format!("{e:?}")))?;
    let mut ids = BTreeMap::new();
    let top = copy_subtree(g, id, &mut scratch, board, &mut ids).ok_or_else(|| InspectError::Unsupported("could not copy the node".into()))?;
    if let Some(t) = scratch.get_mut(top) {
        t.visible = true;
        t.transform = Affine::translate(Vec2::new(-rect.x0, -rect.y0)) * g.world_transform(id);
    }
    export_artboard(&scratch, board, &opts).map_err(unsupported)
}
