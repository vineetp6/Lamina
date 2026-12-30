//! Draws the children of auto-layout Frames at their resolved rectangles (Req 41).
//!
//! The solve is derived per built frame and never stored in the scene graph. The first time a
//! top-level auto-layout Frame is visited its whole tree is solved; descendants reuse that result.

use std::collections::{HashMap, HashSet};

use kurbo::{Affine, Vec2};
use lamina_layout::solve_tree;
use lamina_scene::{Node, NodeId, NodeKind};

#[derive(Default)]
pub(crate) struct LayoutPass {
    solved: HashSet<NodeId>,
    delta: HashMap<NodeId, Vec2>,
    order: HashMap<NodeId, Vec<NodeId>>,
}

impl LayoutPass {
    /// Forgets the results of the previous built frame.
    pub(crate) fn reset(&mut self) {
        self.solved.clear();
        self.delta.clear();
        self.order.clear();
    }

    /// Solves the tree under `id` when it is an auto-layout Frame not solved yet.
    pub(crate) fn ensure(&mut self, graph: &lamina_scene::SceneGraph, id: NodeId, node: &Node) {
        if !matches!(node.kind, NodeKind::Frame { layout: Some(_), .. }) || self.solved.contains(&id) {
            return;
        }
        for (fid, fl) in solve_tree(graph, id) {
            self.solved.insert(fid);
            for c in &fl.children {
                self.delta.insert(c.id, c.delta);
            }
            self.order.insert(fid, fl.paint_order);
        }
    }

    /// Local transform of a node, moved to its resolved position when its parent lays it out.
    pub(crate) fn transform(&self, id: NodeId, own: Affine) -> Affine {
        self.delta.get(&id).map_or(own, |d| Affine::translate(*d) * own)
    }

    /// Children of a laid-out Frame in paint order (z-index, then child order).
    pub(crate) fn paint_order(&self, id: NodeId) -> Option<&[NodeId]> {
        self.order.get(&id).map(Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Size};
    use lamina_scene::{AutoLayout, AxisSizing, SceneGraph, Sizing};

    #[test]
    fn children_move_to_resolved_rects_and_paint_by_z_index() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        let al = AutoLayout { gap: 10.0, ..Default::default() };
        let f = g
            .insert(board, 0, Node::new("f", NodeKind::Frame { size: Size::new(200.0, 100.0), clip: false, constraints: None, layout: Some(al) }))
            .unwrap();
        let mut ids = Vec::new();
        for i in 0..2 {
            let mut n = Node::new("c", NodeKind::Frame { size: Size::new(30.0, 30.0), clip: false, constraints: None, layout: None });
            n.layout_item.width = AxisSizing::new(Sizing::Fixed(30.0));
            n.layout_item.height = AxisSizing::new(Sizing::Fixed(30.0));
            n.layout_item.z_index = 1 - i;
            ids.push(g.insert(f, i as usize, n).unwrap());
        }
        let mut pass = LayoutPass::default();
        pass.ensure(&g, f, g.get(f).unwrap());
        let t = pass.transform(ids[1], Affine::IDENTITY);
        assert_eq!(t * Point::ORIGIN, Point::new(40.0, 0.0));
        assert_eq!(pass.paint_order(f), Some(&[ids[1], ids[0]][..]));
        pass.reset();
        assert!(pass.paint_order(f).is_none());
    }
}
