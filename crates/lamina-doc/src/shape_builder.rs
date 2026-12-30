//! Shape Builder command (Req 11): merge or remove faces of the overlay of several shapes.
//!
//! [`ApplyShapeBuilder`] replaces the source paths with one path per remaining face. The faces
//! named in `merge` become one compound path, and the faces in `remove` are dropped. Faces are
//! numbered as in [`Arrangement`] built from the sources in `sources` order. The whole gesture is
//! one undo step.

use lamina_geom::arrangement::Arrangement;
use lamina_geom::boolean::FillRule;
use lamina_scene::{Node, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::boolean::source_operands;
use crate::commands::{decode, encode, rollback, Composite, InsertNode, RemoveNode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_APPLY_SHAPE_BUILDER: u16 = 302;

#[derive(Serialize, Deserialize)]
struct Repr {
    sources: Vec<NodeId>,
    merge: Vec<usize>,
    remove: Vec<usize>,
    inner: Option<Vec<CommandRecord>>,
}

/// Applies a Shape Builder gesture to `sources`.
pub struct ApplyShapeBuilder {
    pub sources: Vec<NodeId>,
    pub merge: Vec<usize>,
    pub remove: Vec<usize>,
    inner: Option<Composite>,
}

impl ApplyShapeBuilder {
    pub fn new(sources: Vec<NodeId>, merge: Vec<usize>, remove: Vec<usize>) -> Self {
        Self { sources, merge, remove, inner: None }
    }

    pub fn from_record(rec: &CommandRecord) -> Result<Self> {
        let r: Repr = decode(rec)?;
        let inner = r.inner.as_deref().map(Composite::from_records).transpose()?;
        Ok(Self { sources: r.sources, merge: r.merge, remove: r.remove, inner })
    }

    fn build(&self, g: &mut SceneGraph) -> Result<Composite> {
        if self.merge.len() < 2 && self.remove.is_empty() {
            return Err(CommandError::Invalid("shape builder needs two faces to merge or one to remove".into()));
        }
        let (parent, ops) = source_operands(g, &self.sources)?;
        let arrangement = Arrangement::new(&ops, FillRule::NonZero);
        let count = arrangement.face_count();
        if count == 0 {
            return Err(CommandError::Invalid("the shapes have no fillable area".into()));
        }
        if self.merge.iter().chain(&self.remove).any(|i| *i >= count) {
            return Err(CommandError::Invalid("face index is out of range".into()));
        }
        let groups = arrangement.result(&self.merge, &self.remove);
        let siblings = &g.get(parent).ok_or(CommandError::MissingNode(parent))?.children;
        let top = self
            .sources
            .iter()
            .filter_map(|s| siblings.iter().position(|c| c == s))
            .max()
            .ok_or_else(|| CommandError::Invalid("shape builder sources are not attached".into()))?;
        let (fill, stroke) = match g.get(self.sources[0]).map(|n| &n.kind) {
            Some(NodeKind::VectorPath { fill, stroke, .. }) => (*fill, *stroke),
            _ => (None, None),
        };
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        let mut fail = None;
        for (i, subpaths) in groups.into_iter().enumerate() {
            let node = Node::new("Shape", NodeKind::VectorPath { subpaths, fill, stroke });
            let mut ins = InsertNode::new(parent, top + 1 + i, node);
            match ins.apply(g) {
                Ok(()) => cmds.push(Box::new(ins)),
                Err(e) => {
                    fail = Some(e);
                    break;
                }
            }
        }
        if fail.is_none() {
            // Remove from the highest sibling index down so undo restores each at its own index.
            let mut order: Vec<(usize, NodeId)> = self
                .sources
                .iter()
                .filter_map(|s| g.get(parent).and_then(|p| p.children.iter().position(|c| c == s)).map(|i| (i, *s)))
                .collect();
            order.sort_unstable_by(|a, b| b.cmp(a));
            for (_, id) in order {
                let mut rm = RemoveNode::new(id);
                match rm.apply(g) {
                    Ok(()) => cmds.push(Box::new(rm)),
                    Err(e) => {
                        fail = Some(e);
                        break;
                    }
                }
            }
        }
        if let Some(e) = fail {
            rollback(g, &mut cmds);
            return Err(e);
        }
        Ok(Composite::new(cmds))
    }
}

impl Command for ApplyShapeBuilder {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        match &mut self.inner {
            Some(c) => c.apply(g),
            None => {
                self.inner = Some(self.build(g)?);
                Ok(())
            }
        }
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        self.inner
            .as_mut()
            .ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?
            .revert(g)
    }

    fn serialize(&self) -> CommandRecord {
        encode(
            KIND_APPLY_SHAPE_BUILDER,
            &Repr {
                sources: self.sources.clone(),
                merge: self.merge.clone(),
                remove: self.remove.clone(),
                inner: self.inner.as_ref().map(Composite::records),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::boolean::filled_area;
    use lamina_geom::kurbo::{Rect, Size};
    use lamina_geom::primitives;

    fn setup() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mk = |r: Rect| {
            Node::new("S", NodeKind::VectorPath { subpaths: vec![primitives::rectangle(r)], fill: None, stroke: None })
        };
        let a = d.graph.insert(board, 0, mk(Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let b = d.graph.insert(board, 1, mk(Rect::new(5.0, 5.0, 15.0, 15.0))).unwrap();
        (d, board, a, b)
    }

    fn area_of(d: &Document, id: NodeId) -> f64 {
        match &d.graph.get(id).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => filled_area(subpaths, FillRule::NonZero),
            _ => panic!(),
        }
    }

    #[test]
    fn remove_and_merge_are_one_undoable_command() {
        let (mut d, board, a, b) = setup();
        let before = d.graph.clone();
        let ops = source_operands(&d.graph, &[a, b]).unwrap().1;
        let arr = Arrangement::new(&ops, FillRule::NonZero);
        let face = |x: f64, y: f64| arr.face_at(lamina_geom::kurbo::Point::new(x, y)).unwrap();
        let (f0, f1) = (face(2.0, 2.0), face(7.0, 7.0));
        d.execute(Box::new(ApplyShapeBuilder::new(vec![a, b], vec![f0, f1], vec![]))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        let kids = d.graph.get(board).unwrap().children.clone();
        assert_eq!(kids.len(), 2);
        let total: f64 = kids.iter().map(|k| area_of(&d, *k)).sum();
        assert!((total - 175.0).abs() < 1e-6);
        let rec = d.history.done()[0].serialize();
        assert_eq!(rec.kind, KIND_APPLY_SHAPE_BUILDER);
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        // undo does not rewind the id counter by design; compare node contents only
        assert!(d.graph.iter().eq(before.iter()));
        d.redo().unwrap();
        d.undo().unwrap();
        d.execute(Box::new(ApplyShapeBuilder::new(vec![a, b], vec![], vec![f1]))).unwrap();
        let kids = d.graph.get(board).unwrap().children.clone();
        let total: f64 = kids.iter().map(|k| area_of(&d, *k)).sum();
        assert!((total - 150.0).abs() < 1e-6);
    }

    #[test]
    fn invalid_requests_fail_without_changes() {
        let (mut d, _, a, b) = setup();
        let before = d.graph.clone();
        for cmd in [
            ApplyShapeBuilder::new(vec![a, b], vec![0], vec![]),
            ApplyShapeBuilder::new(vec![a], vec![0, 1], vec![]),
            ApplyShapeBuilder::new(vec![a, b], vec![], vec![99]),
        ] {
            assert!(d.execute(Box::new(cmd)).is_err());
        }
        assert_eq!(d.graph, before);
        assert!(!d.history.can_undo());
    }
}
