//! On-path anchor insertion (Req 1.1, 1.5): one [`Command`] that subdivides a segment of a
//! Vector_Path at parameter `t`.

use lamina_geom::insert::insert_anchor_at;
use lamina_geom::SubPath;
use lamina_scene::{NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_INSERT_ANCHOR: u16 = 14;

/// Inserts an anchor into segment `segment` of sub-path `subpath` at parameter `t` (clamped to
/// `[0.001, 0.999]`). The outline does not change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InsertAnchor {
    pub id: NodeId,
    pub subpath: usize,
    pub segment: usize,
    pub t: f64,
    old: Option<SubPath>,
}

impl InsertAnchor {
    pub fn new(id: NodeId, subpath: usize, segment: usize, t: f64) -> Self {
        Self { id, subpath, segment, t, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn subpath_mut(g: &mut SceneGraph, id: NodeId, index: usize) -> Result<&mut SubPath> {
    match &mut g.get_mut(id).ok_or(CommandError::MissingNode(id))?.kind {
        NodeKind::VectorPath { subpaths, .. } => subpaths
            .get_mut(index)
            .ok_or_else(|| CommandError::Invalid("sub-path index out of range".into())),
        _ => Err(CommandError::Invalid("node is not a vector path".into())),
    }
}

impl Command for InsertAnchor {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let sp = subpath_mut(g, self.id, self.subpath)?;
        let before = sp.clone();
        insert_anchor_at(sp, self.segment, self.t).map_err(|e| CommandError::Invalid(e.to_string()))?;
        self.old = Some(before);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        *subpath_mut(g, self.id, self.subpath)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_INSERT_ANCHOR, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::{Anchor, SplineSolver};
    use lamina_scene::kurbo::{Point, Size};
    use lamina_scene::Node;

    #[test]
    fn insert_is_one_undoable_command_and_round_trips() {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mut sp = SubPath::new(
            vec![Anchor::smooth(Point::new(0.0, 0.0)), Anchor::smooth(Point::new(40.0, 30.0)), Anchor::smooth(Point::new(90.0, 0.0))],
            false,
        );
        SplineSolver::solve_all(&mut sp);
        let id = d.graph.insert(board, 0, Node::vector_path("P", vec![sp.clone()])).unwrap();
        d.execute(Box::new(InsertAnchor::new(id, 0, 1, 0.4))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        let n = |d: &Document| match &d.graph.get(id).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => subpaths[0].anchors.len(),
            _ => 0,
        };
        assert_eq!(n(&d), 4);
        let rec = d.history.done()[0].serialize();
        assert_eq!(rec.kind, KIND_INSERT_ANCHOR);
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(n(&d), 3);
        let mut bad = InsertAnchor::new(id, 0, 9, 0.5);
        assert!(bad.apply(&mut d.graph).is_err());
    }
}
