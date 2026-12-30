//! Graph edits recorded as a node-level diff.
//!
//! [`DiffEdit`] runs a [`GraphOp`] on a copy of the graph the first time it is applied, keeps
//! only the nodes that changed (before and after), and replays that diff for redo and undo. Ids
//! of created nodes therefore stay stable across undo and redo, the command serialises to just
//! the changed nodes, and a failing op leaves the graph untouched.

use std::collections::BTreeMap;

use lamina_scene::{Node, NodeId, SceneGraph};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct NodeChange {
    id: NodeId,
    before: Option<Node>,
    after: Option<Node>,
}

/// Nodes that differ between two graphs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GraphDiff {
    changes: Vec<NodeChange>,
    /// Id counter of the graph after the edit.
    next_id: u64,
}

impl GraphDiff {
    /// The diff that turns `before` into `after`. Both must share a root.
    pub fn between(before: &SceneGraph, after: &SceneGraph) -> Self {
        let mut changes = Vec::new();
        let mut b = before.iter().peekable();
        let mut a = after.iter().peekable();
        loop {
            match (b.peek().copied(), a.peek().copied()) {
                (None, None) => break,
                (Some(x), None) => {
                    changes.push(NodeChange { id: x.id, before: Some(x.clone()), after: None });
                    b.next();
                }
                (None, Some(y)) => {
                    changes.push(NodeChange { id: y.id, before: None, after: Some(y.clone()) });
                    a.next();
                }
                (Some(x), Some(y)) if x.id < y.id => {
                    changes.push(NodeChange { id: x.id, before: Some(x.clone()), after: None });
                    b.next();
                }
                (Some(x), Some(y)) if x.id > y.id => {
                    changes.push(NodeChange { id: y.id, before: None, after: Some(y.clone()) });
                    a.next();
                }
                (Some(x), Some(y)) => {
                    if x != y {
                        changes.push(NodeChange { id: x.id, before: Some(x.clone()), after: Some(y.clone()) });
                    }
                    b.next();
                    a.next();
                }
            }
        }
        Self { changes, next_id: after.next_id().max(before.next_id()) }
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Moves the graph to the "after" state (`forward`) or back to "before". Fails, leaving the
    /// graph unchanged, if the graph is not in the state the diff expects.
    fn replay(&self, g: &mut SceneGraph, forward: bool) -> Result<()> {
        let mut map: BTreeMap<NodeId, Node> = g.iter().map(|n| (n.id, n.clone())).collect();
        for c in &self.changes {
            let (from, to) = if forward { (&c.before, &c.after) } else { (&c.after, &c.before) };
            if map.get(&c.id) != from.as_ref() {
                return Err(CommandError::Invalid("the document changed since this edit was made".into()));
            }
            match to {
                Some(n) => map.insert(c.id, n.clone()),
                None => map.remove(&c.id),
            };
        }
        let next_id = g.next_id().max(self.next_id);
        *g = SceneGraph::from_parts(map.into_values().collect(), g.root(), next_id)
            .map_err(|e| CommandError::Invalid(format!("edit would corrupt the scene graph: {e}")))?;
        Ok(())
    }
}

/// A graph edit that [`DiffEdit`] can run.
pub trait GraphOp: Clone + Serialize + DeserializeOwned + Send + 'static {
    /// Command kind used in serialised records.
    const KIND: u16;

    /// Edits `g` and returns the ids of the nodes it created, in a documented order. `g` is a
    /// scratch copy: on `Err` it is discarded.
    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>>;
}

#[derive(Serialize, Deserialize)]
struct Repr<O> {
    op: O,
    diff: Option<GraphDiff>,
    created: Vec<NodeId>,
}

/// One undoable [`Command`] that runs a [`GraphOp`].
pub struct DiffEdit<O: GraphOp> {
    pub op: O,
    diff: Option<GraphDiff>,
    created: Vec<NodeId>,
}

impl<O: GraphOp> DiffEdit<O> {
    pub fn new(op: O) -> Self {
        Self { op, diff: None, created: Vec::new() }
    }

    pub fn from_record(rec: &CommandRecord) -> Result<Self> {
        let r: Repr<O> = decode(rec)?;
        Ok(Self { op: r.op, diff: r.diff, created: r.created })
    }

    /// Nodes the op created, once applied.
    pub fn created(&self) -> &[NodeId] {
        &self.created
    }
}

impl<O: GraphOp> Command for DiffEdit<O> {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(d) = &self.diff {
            return d.replay(g, true);
        }
        let mut work = g.clone();
        let created = self.op.perform(&mut work)?;
        self.diff = Some(GraphDiff::between(g, &work));
        self.created = created;
        *g = work;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        self.diff
            .as_ref()
            .ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?
            .replay(g, false)
    }

    fn serialize(&self) -> CommandRecord {
        encode(O::KIND, &Repr { op: self.op.clone(), diff: self.diff.clone(), created: self.created.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;

    #[derive(Clone, Serialize, Deserialize)]
    struct AddAndRename;

    impl GraphOp for AddAndRename {
        const KIND: u16 = 9999;
        fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
            let ab = g.get(g.root()).and_then(|r| r.children.first().copied()).ok_or(CommandError::Invalid("no board".into()))?;
            g.get_mut(ab).unwrap().name = "renamed".into();
            let id = g.insert(ab, 0, Node::group("g"))?;
            Ok(vec![id])
        }
    }

    #[test]
    fn replays_exactly_and_keeps_created_ids() {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(5.0, 5.0))).unwrap();
        let before = d.graph.clone();
        let mut cmd = DiffEdit::new(AddAndRename);
        cmd.apply(&mut d.graph).unwrap();
        let after = d.graph.clone();
        let made = cmd.created()[0];
        assert_eq!(d.graph.get(ab).unwrap().name, "renamed");
        cmd.revert(&mut d.graph).unwrap();
        assert!(d.graph.get(made).is_none() && d.graph.get(ab).unwrap().name == "A");
        cmd.apply(&mut d.graph).unwrap();
        assert_eq!(d.graph.iter().cloned().collect::<Vec<_>>(), after.iter().cloned().collect::<Vec<_>>());
        assert!(d.graph.get(made).is_some());
        // A serialised copy replays the same way.
        let mut copy = DiffEdit::<AddAndRename>::from_record(&cmd.serialize()).unwrap();
        copy.revert(&mut d.graph).unwrap();
        assert_eq!(d.graph.iter().count(), before.iter().count());
        // Replaying onto a graph in the wrong state is refused.
        d.graph.get_mut(ab).unwrap().name = "other".into();
        assert!(copy.apply(&mut d.graph).is_err());
    }

    #[test]
    fn failing_op_changes_nothing() {
        let mut g = SceneGraph::new();
        let before = g.clone();
        assert!(DiffEdit::new(AddAndRename).apply(&mut g).is_err());
        assert_eq!(g, before);
    }
}
