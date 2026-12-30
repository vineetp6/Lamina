//! Convert to Path (Req 5.5): replaces a primitive with its equivalent Vector_Path in one
//! [`Command`].

use lamina_geom::primitives::PrimitiveSpec;
use lamina_geom::SubPath;
use lamina_scene::{NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_CONVERT_TO_PATH: u16 = 13;

/// Replaces the geometry of `id` with the plain anchors generated from `spec`. The node keeps
/// its id, style and transform; the primitive parameters are no longer tracked afterwards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConvertToPath {
    pub id: NodeId,
    pub spec: PrimitiveSpec,
    old: Option<Vec<SubPath>>,
}

impl ConvertToPath {
    pub fn new(id: NodeId, spec: PrimitiveSpec) -> Self {
        Self { id, spec, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn subpaths_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut Vec<SubPath>> {
    match &mut g.get_mut(id).ok_or(CommandError::MissingNode(id))?.kind {
        NodeKind::VectorPath { subpaths, .. } => Ok(subpaths),
        _ => Err(CommandError::Invalid("node is not a vector path".into())),
    }
}

impl Command for ConvertToPath {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let sp = self.spec.to_subpath();
        let finite = sp.anchors.iter().all(|a| {
            [a.pos.x, a.pos.y, a.handle_in.x, a.handle_in.y, a.handle_out.x, a.handle_out.y]
                .iter()
                .all(|v| v.is_finite())
        });
        if !finite {
            return Err(CommandError::Invalid("primitive parameters are not finite".into()));
        }
        let target = subpaths_mut(g, self.id)?;
        self.old = Some(std::mem::replace(target, vec![sp]));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        *subpaths_mut(g, self.id)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CONVERT_TO_PATH, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::primitives;
    use lamina_geom::kurbo::Rect;
    use lamina_scene::{Fill, Node, Rgba};

    #[test]
    fn convert_is_one_undoable_command_and_round_trips() {
        let mut d = Document::new();
        let root = d.graph.root();
        let spec = PrimitiveSpec::Rectangle { rect: Rect::new(0.0, 0.0, 50.0, 30.0), radii: [5.0; 4], smoothing: 0.5 };
        let node = Node::new(
            "R",
            NodeKind::VectorPath {
                subpaths: vec![primitives::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0))],
                fill: Some(Fill { color: Rgba::BLACK, rule: Default::default() }),
                stroke: None,
            },
        );
        let board = d.graph.insert(root, 0, Node::artboard("A", lamina_scene::kurbo::Size::new(100.0, 100.0))).unwrap();
        let id = d.graph.insert(board, 0, node).unwrap();
        let before = d.graph.get(id).unwrap().clone();
        d.execute(Box::new(ConvertToPath::new(id, spec.clone()))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        match &d.graph.get(id).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => assert_eq!(subpaths, &vec![spec.to_subpath()]),
            _ => panic!(),
        }
        let rec = d.history.done()[0].serialize();
        assert_eq!(rec.kind, KIND_CONVERT_TO_PATH);
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(d.graph.get(id).unwrap(), &before);
        let mut bad = ConvertToPath::new(root, spec);
        assert!(bad.apply(&mut d.graph).is_err());
    }
}
