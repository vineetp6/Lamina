//! `Group` and `Ungroup`, built from [`InsertNode`], [`Reparent`] and [`RemoveNode`] members so
//! that undo, redo and serialization reuse the primitive commands.

use lamina_scene::{Node, NodeId, NodeKind, SceneError, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{
    decode, encode, rollback, Composite, InsertNode, RemoveNode, Reparent, KIND_GROUP, KIND_UNGROUP,
};
use crate::{Command, CommandError, CommandRecord, Result};

#[derive(Serialize, Deserialize)]
struct GroupRepr {
    ids: Vec<NodeId>,
    name: String,
    inner: Option<Vec<CommandRecord>>,
}

#[derive(Serialize, Deserialize)]
struct UngroupRepr {
    group: NodeId,
    inner: Option<Vec<CommandRecord>>,
}

/// Applies `cmds` in order; on failure reverts the ones already applied.
fn run(g: &mut SceneGraph, mut cmds: Vec<Box<dyn Command>>) -> Result<Composite> {
    for i in 0..cmds.len() {
        if let Err(e) = cmds[i].apply(g) {
            rollback(g, &mut cmds[..i]);
            return Err(e);
        }
    }
    Ok(Composite::new(cmds))
}

/// Wraps sibling Nodes in a new Group placed where the topmost member was. World transforms of
/// the members are preserved (the Group's own transform is identity).
pub struct Group {
    pub ids: Vec<NodeId>,
    pub name: String,
    inner: Option<Composite>,
}

impl Group {
    pub fn new(ids: Vec<NodeId>, name: impl Into<String>) -> Self {
        Self { ids, name: name.into(), inner: None }
    }

    pub fn from_record(rec: &CommandRecord) -> Result<Self> {
        let r: GroupRepr = decode(rec)?;
        let inner = r.inner.as_deref().map(Composite::from_records).transpose()?;
        Ok(Self { ids: r.ids, name: r.name, inner })
    }

    fn build(&self, g: &mut SceneGraph) -> Result<Composite> {
        if self.ids.is_empty() {
            return Err(CommandError::Invalid("nothing to group".into()));
        }
        let mut parent = None;
        let mut members = Vec::with_capacity(self.ids.len());
        for id in &self.ids {
            if *id == g.root() {
                return Err(SceneError::RootImmutable.into());
            }
            let n = g.get(*id).ok_or(CommandError::MissingNode(*id))?;
            if matches!(n.kind, NodeKind::Artboard { .. }) {
                return Err(CommandError::Invalid("artboards cannot be grouped".into()));
            }
            let p = n.parent.ok_or(SceneError::RootImmutable)?;
            if *parent.get_or_insert(p) != p {
                return Err(CommandError::Invalid("grouped nodes must share a parent".into()));
            }
            let idx = g
                .get(p)
                .and_then(|pn| pn.children.iter().position(|c| c == id))
                .ok_or(CommandError::MissingNode(*id))?;
            members.push((idx, *id));
        }
        members.sort_unstable();
        if members.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(CommandError::Invalid("duplicate node in group".into()));
        }
        let parent = parent.ok_or_else(|| CommandError::Invalid("nothing to group".into()))?;
        let top = members.last().map_or(0, |m| m.0);

        let mut insert = InsertNode::new(parent, top + 1, Node::group(self.name.clone()));
        insert.apply(g)?;
        let gid = insert.inserted_id().ok_or_else(|| CommandError::Invalid("group not inserted".into()))?;
        let mut cmds: Vec<Box<dyn Command>> = vec![Box::new(insert)];
        for (_, id) in members {
            let at = g.get(gid).map_or(0, |n| n.children.len());
            let mut r = Reparent::new(id, gid, at);
            if let Err(e) = r.apply(g) {
                rollback(g, &mut cmds);
                return Err(e);
            }
            cmds.push(Box::new(r));
        }
        Ok(Composite::new(cmds))
    }
}

impl Command for Group {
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
        self.inner.as_mut().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?.revert(g)
    }

    fn serialize(&self) -> CommandRecord {
        encode(
            KIND_GROUP,
            &GroupRepr {
                ids: self.ids.clone(),
                name: self.name.clone(),
                inner: self.inner.as_ref().map(Composite::records),
            },
        )
    }
}

/// Dissolves a Group, moving its children (in z-order) to the Group's parent at the Group's
/// position, preserving world transforms.
pub struct Ungroup {
    pub group: NodeId,
    inner: Option<Composite>,
}

impl Ungroup {
    pub fn new(group: NodeId) -> Self {
        Self { group, inner: None }
    }

    pub fn from_record(rec: &CommandRecord) -> Result<Self> {
        let r: UngroupRepr = decode(rec)?;
        let inner = r.inner.as_deref().map(Composite::from_records).transpose()?;
        Ok(Self { group: r.group, inner })
    }

    fn build(&self, g: &mut SceneGraph) -> Result<Composite> {
        if self.group == g.root() {
            return Err(SceneError::RootImmutable.into());
        }
        let n = g.get(self.group).ok_or(CommandError::MissingNode(self.group))?;
        if !matches!(n.kind, NodeKind::Group) {
            return Err(CommandError::Invalid("node is not a group".into()));
        }
        let parent = n.parent.ok_or(SceneError::RootImmutable)?;
        let children = n.children.clone();
        let idx = g
            .get(parent)
            .and_then(|p| p.children.iter().position(|c| *c == self.group))
            .ok_or(CommandError::MissingNode(parent))?;
        let mut cmds: Vec<Box<dyn Command>> = Vec::with_capacity(children.len() + 1);
        for (i, c) in children.into_iter().enumerate() {
            cmds.push(Box::new(Reparent::new(c, parent, idx + i)));
        }
        cmds.push(Box::new(RemoveNode::new(self.group)));
        run(g, cmds)
    }
}

impl Command for Ungroup {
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
        self.inner.as_mut().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?.revert(g)
    }

    fn serialize(&self) -> CommandRecord {
        encode(
            KIND_UNGROUP,
            &UngroupRepr { group: self.group, inner: self.inner.as_ref().map(Composite::records) },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::deserialize_command;
    use crate::Document;
    use lamina_scene::kurbo::{Affine, Size, Vec2};

    fn nodes_of(g: &SceneGraph) -> Vec<Node> {
        let mut v: Vec<Node> = g.iter().cloned().collect();
        v.sort_by_key(|n| n.id);
        v
    }

    fn setup() -> (Document, NodeId, Vec<NodeId>) {
        let mut d = Document::new();
        let root = d.graph.root();
        let mut ab = Node::artboard("A", Size::new(100.0, 100.0));
        ab.transform = Affine::translate(Vec2::new(5.0, 5.0));
        let a = d.graph.insert(root, 0, ab).unwrap();
        let mut ids = Vec::new();
        for i in 0..4 {
            let mut n = Node::vector_path(format!("p{i}"), vec![]);
            n.transform = Affine::translate(Vec2::new(i as f64, 1.0)) * Affine::rotate(0.1 * i as f64);
            ids.push(d.graph.insert(a, i, n).unwrap());
        }
        (d, a, ids)
    }

    #[test]
    fn group_and_ungroup_preserve_world_transforms_and_undo() {
        let (mut d, a, ids) = setup();
        let original = d.graph.clone();
        let worlds: Vec<_> = ids.iter().map(|i| d.graph.world_transform(*i).as_coeffs()).collect();

        // Group p0, p2 (given out of order); p3 stays above, p1 stays between.
        d.execute(Box::new(Group::new(vec![ids[2], ids[0]], "G"))).unwrap();
        d.graph.validate().unwrap();
        let gid = d.graph.get(ids[0]).unwrap().parent.unwrap();
        assert_eq!(d.graph.get(gid).unwrap().children, vec![ids[0], ids[2]]);
        assert_eq!(d.graph.get(a).unwrap().children, vec![ids[1], gid, ids[3]]);
        for (i, w) in ids.iter().zip(&worlds) {
            for (x, y) in d.graph.world_transform(*i).as_coeffs().iter().zip(w) {
                assert!((x - y).abs() < 1e-9);
            }
        }
        let grouped = d.graph.clone();

        d.undo().unwrap();
        assert_eq!(nodes_of(&d.graph), nodes_of(&original));
        d.redo().unwrap();
        assert_eq!(nodes_of(&d.graph), nodes_of(&grouped));

        // Serialized history reverts correctly.
        let rec = d.history.done()[0].serialize();
        let mut restored = deserialize_command(&rec).unwrap();
        let mut g = d.graph.clone();
        restored.revert(&mut g).unwrap();
        assert_eq!(nodes_of(&g), nodes_of(&original));

        d.execute(Box::new(Ungroup::new(gid))).unwrap();
        d.graph.validate().unwrap();
        assert!(!d.graph.contains(gid));
        assert_eq!(d.graph.get(a).unwrap().children, vec![ids[1], ids[0], ids[2], ids[3]]);
        d.undo().unwrap();
        assert_eq!(nodes_of(&d.graph), nodes_of(&grouped));
    }

    #[test]
    fn invalid_group_requests_fail_cleanly() {
        let (mut d, a, ids) = setup();
        let before = d.graph.clone();
        assert!(d.execute(Box::new(Group::new(vec![], "G"))).is_err());
        assert!(d.execute(Box::new(Group::new(vec![a], "G"))).is_err());
        assert!(d.execute(Box::new(Group::new(vec![ids[0], ids[0]], "G"))).is_err());
        assert!(d.execute(Box::new(Group::new(vec![ids[0], NodeId(77)], "G"))).is_err());
        assert!(d.execute(Box::new(Ungroup::new(ids[0]))).is_err());
        assert_eq!(d.graph, before);
    }
}
