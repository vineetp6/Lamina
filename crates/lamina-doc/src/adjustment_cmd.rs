//! Adjustment Layer commands (Req 27).
//!
//! * [`CreateAdjustment`] inserts an Adjustment node.
//! * [`SetAdjustmentParams`] replaces its parameters in one undoable step, so dragging a
//!   slider can be coalesced by the caller into a single history entry.
//!
//! Both validate the parameters before touching the graph. A node's Layer_Mask is handled by
//! the normal compositing commands; the compositor applies the adjustment only where the mask
//! is visible.

use lamina_scene::{AdjustmentKind, Node, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_CREATE_ADJUSTMENT: u16 = 480;
pub const KIND_SET_ADJUSTMENT_PARAMS: u16 = 481;

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn validate(kind: &AdjustmentKind) -> Result<()> {
    kind.validate().map_err(CommandError::Invalid)
}

/// Inserts an Adjustment node under `parent` at `index`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateAdjustment {
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    pub kind: AdjustmentKind,
    node: Option<NodeId>,
    removed: Option<SubtreeData>,
}

impl CreateAdjustment {
    pub fn new(parent: NodeId, index: usize, name: impl Into<String>, kind: AdjustmentKind) -> Self {
        Self { parent, index, name: name.into(), kind, node: None, removed: None }
    }

    /// The Adjustment node once applied.
    pub fn node_id(&self) -> Option<NodeId> {
        self.node
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for CreateAdjustment {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(sub) = self.removed.clone() {
            g.restore(sub.into())?;
            self.removed = None;
            return Ok(());
        }
        validate(&self.kind)?;
        let node = Node::new(self.name.clone(), NodeKind::Adjustment { kind: self.kind.clone() });
        self.node = Some(g.insert(self.parent, self.index, node)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let id = self.node.ok_or_else(not_applied)?;
        self.removed = Some(g.remove(id)?.into());
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_CREATE_ADJUSTMENT, self)
    }
}

/// Replaces the parameters of an Adjustment node. The adjustment type may change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetAdjustmentParams {
    pub id: NodeId,
    pub kind: AdjustmentKind,
    old: Option<AdjustmentKind>,
}

impl SetAdjustmentParams {
    pub fn new(id: NodeId, kind: AdjustmentKind) -> Self {
        Self { id, kind, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn slot(g: &mut SceneGraph, id: NodeId) -> Result<&mut AdjustmentKind> {
    let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    match &mut node.kind {
        NodeKind::Adjustment { kind } => Ok(kind),
        _ => Err(CommandError::Invalid("node is not an adjustment".into())),
    }
}

impl Command for SetAdjustmentParams {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        validate(&self.kind)?;
        let k = slot(g, self.id)?;
        self.old = Some(std::mem::replace(k, self.kind.clone()));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        *slot(g, self.id)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_ADJUSTMENT_PARAMS, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deserialize_command, Document};
    use lamina_scene::kurbo::Size;

    fn doc() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        (d, board)
    }

    #[test]
    fn create_and_set_are_undoable_and_round_trip() {
        let (mut d, board) = doc();
        let before = d.graph.get(board).unwrap().clone();
        let mut c = CreateAdjustment::new(board, 0, "Exposure", AdjustmentKind::default_for("exposure").unwrap());
        c.apply(&mut d.graph).unwrap();
        assert!(c.node_id().is_some());
        c.revert(&mut d.graph).unwrap();
        assert_eq!(d.graph.get(board).unwrap(), &before);
        d.execute(Box::new(CreateAdjustment::new(board, 0, "Exposure", AdjustmentKind::default_for("exposure").unwrap())))
            .unwrap();
        let id2 = d.graph.get(board).unwrap().children[0];

        let new = AdjustmentKind::Exposure { exposure: 1.5, offset: 0.0, gamma: 1.0 };
        d.execute(Box::new(SetAdjustmentParams::new(id2, new.clone()))).unwrap();
        assert_eq!(d.graph.get(id2).unwrap().kind, NodeKind::Adjustment { kind: new });
        d.undo().unwrap();
        assert_eq!(
            d.graph.get(id2).unwrap().kind,
            NodeKind::Adjustment { kind: AdjustmentKind::default_for("exposure").unwrap() }
        );

        let rec = Command::serialize(&SetAdjustmentParams::new(id2, AdjustmentKind::Invert));
        assert_eq!(deserialize_command(&rec).unwrap().serialize(), rec);
    }

    #[test]
    fn invalid_params_and_wrong_node_fail_cleanly() {
        let (mut d, board) = doc();
        let bad = AdjustmentKind::Exposure { exposure: 99.0, offset: 0.0, gamma: 1.0 };
        assert!(d.execute(Box::new(CreateAdjustment::new(board, 0, "x", bad.clone()))).is_err());
        assert!(d.graph.get(board).unwrap().children.is_empty());
        assert!(d.execute(Box::new(SetAdjustmentParams::new(board, AdjustmentKind::Invert))).is_err());
        d.execute(Box::new(CreateAdjustment::new(board, 0, "i", AdjustmentKind::Invert))).unwrap();
        let id = d.graph.get(board).unwrap().children[0];
        assert!(d.execute(Box::new(SetAdjustmentParams::new(id, bad))).is_err());
    }
}
