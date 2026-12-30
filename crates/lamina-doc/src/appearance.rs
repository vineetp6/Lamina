//! Appearance Stack commands (Req 12): edit and reorder items, Offset Path and Expand
//! Appearance. Each is one undoable [`Command`]; Offset Path and Expand Appearance are
//! [`Composite`]s of the basic insert and remove commands, so they serialise and replay like any
//! other history entry.

use lamina_geom::stroke::{bez_to_subpaths, offset_path, stroke_outline, DEFAULT_TOLERANCE};
use lamina_geom::{kurbo::BezPath, to_bez_path};
use lamina_scene::{
    effective_items, Appearance, AppearanceItem, FillRule, Fill, Join, Node, NodeId, NodeKind, SceneError, SceneGraph,
};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, Composite, InsertNode, RemoveNode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_SET_APPEARANCE: u16 = 40;
pub const KIND_REORDER_APPEARANCE: u16 = 41;

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn appearance_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut Appearance> {
    if id == g.root() {
        return Err(SceneError::RootImmutable.into());
    }
    Ok(&mut g.get_mut(id).ok_or(CommandError::MissingNode(id))?.appearance)
}

fn finite_items(a: &Appearance) -> bool {
    a.strokes.iter().all(|s| {
        s.stroke.width.is_finite()
            && s.stroke.width >= 0.0
            && s.stroke.miter_limit.is_finite()
            && s.stroke.miter_limit >= 1.0
            && s.dash_offset.is_finite()
            && s.dashes.iter().all(|d| d.is_finite() && *d >= 0.0)
    })
}

/// Replaces a Node's whole Appearance (add, remove and edit items in one step).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetAppearance {
    pub id: NodeId,
    pub appearance: Appearance,
    old: Option<Appearance>,
}

impl SetAppearance {
    pub fn new(id: NodeId, appearance: Appearance) -> Self {
        Self { id, appearance, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetAppearance {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !finite_items(&self.appearance) {
            return Err(CommandError::Invalid("stroke widths, miter limits and dashes must be finite and not negative".into()));
        }
        let slot = appearance_mut(g, self.id)?;
        self.old = Some(std::mem::replace(slot, self.appearance.clone()));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        *appearance_mut(g, self.id)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_APPEARANCE, self)
    }
}

/// Moves the item at paint position `from` to position `to`, so the Node is redrawn in the new
/// order (Req 12.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReorderAppearanceItem {
    pub id: NodeId,
    pub from: usize,
    pub to: usize,
    old: Option<Appearance>,
}

impl ReorderAppearanceItem {
    pub fn new(id: NodeId, from: usize, to: usize) -> Self {
        Self { id, from, to, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for ReorderAppearanceItem {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let slot = appearance_mut(g, self.id)?;
        let mut next = slot.clone();
        if !next.move_item(self.from, self.to) {
            return Err(CommandError::Invalid("appearance item position is out of range".into()));
        }
        self.old = Some(std::mem::replace(slot, next));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        *appearance_mut(g, self.id)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_REORDER_APPEARANCE, self)
    }
}

fn vector_subpaths(g: &SceneGraph, id: NodeId) -> Result<(&Node, &Vec<lamina_geom::SubPath>)> {
    let node = g.get(id).ok_or(CommandError::MissingNode(id))?;
    match &node.kind {
        NodeKind::VectorPath { subpaths, .. } => Ok((node, subpaths)),
        _ => Err(CommandError::Invalid("node is not a vector path".into())),
    }
}

fn path_of(subpaths: &[lamina_geom::SubPath]) -> BezPath {
    let mut path = BezPath::new();
    for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
        path.extend(to_bez_path(sp).elements().iter().copied());
    }
    path
}

fn kurbo_join(j: Join) -> lamina_geom::kurbo::Join {
    match j {
        Join::Miter => lamina_geom::kurbo::Join::Miter,
        Join::Round => lamina_geom::kurbo::Join::Round,
        Join::Bevel => lamina_geom::kurbo::Join::Bevel,
    }
}

/// Offset geometry of a Vector_Path in its local space, as editable sub-paths. Used for the live
/// preview and by [`offset_path_command`].
pub fn offset_subpaths(g: &SceneGraph, id: NodeId, distance: f64, join: Join, miter_limit: f64) -> Result<Vec<lamina_geom::SubPath>> {
    if !distance.is_finite() || !miter_limit.is_finite() || miter_limit < 1.0 {
        return Err(CommandError::Invalid("offset distance and miter limit must be finite (miter limit at least 1)".into()));
    }
    let (_, subpaths) = vector_subpaths(g, id)?;
    let out = offset_path(&path_of(subpaths), distance, kurbo_join(join), miter_limit, DEFAULT_TOLERANCE);
    Ok(bez_to_subpaths(&out))
}

/// Offset Path (Req 12.4): inserts a new Vector_Path, right above `id`, whose outline lies
/// `distance` away from the original (negative moves inwards). The original is kept. Undo removes
/// the new Node in one step.
pub fn offset_path_command(g: &SceneGraph, id: NodeId, distance: f64, join: Join, miter_limit: f64) -> Result<Composite> {
    let subs = offset_subpaths(g, id, distance, join, miter_limit)?;
    if subs.is_empty() {
        return Err(CommandError::Invalid("the offset path is empty".into()));
    }
    let (node, _) = vector_subpaths(g, id)?;
    let parent = node.parent.ok_or(SceneError::RootImmutable)?;
    let index = g
        .get(parent)
        .and_then(|p| p.children.iter().position(|c| *c == id))
        .ok_or(CommandError::MissingNode(parent))?;
    let mut copy = node.clone();
    copy.id = NodeId::UNASSIGNED;
    copy.parent = None;
    copy.children = Vec::new();
    copy.name = format!("{} offset", node.name);
    if let NodeKind::VectorPath { subpaths, .. } = &mut copy.kind {
        *subpaths = subs;
    }
    Ok(Composite::new(vec![Box::new(InsertNode::new(parent, index + 1, copy))]))
}

/// Expand Appearance (Req 12.5): replaces a Vector_Path with plain Vector_Paths, one per fill,
/// one per stroke outline (plus one for its arrowheads), in paint order. Each only has a fill, so
/// the result renders like the original stack. Effects are not expanded and are dropped from the
/// result. Nodes with children are rejected.
pub fn expand_appearance_command(g: &SceneGraph, id: NodeId) -> Result<Composite> {
    let (node, subpaths) = vector_subpaths(g, id)?;
    if !node.children.is_empty() {
        return Err(CommandError::Invalid("cannot expand a node that has children".into()));
    }
    let parent = node.parent.ok_or(SceneError::RootImmutable)?;
    let index = g
        .get(parent)
        .and_then(|p| p.children.iter().position(|c| *c == id))
        .ok_or(CommandError::MissingNode(parent))?;
    let NodeKind::VectorPath { fill, stroke, .. } = &node.kind else {
        return Err(CommandError::Invalid("node is not a vector path".into()));
    };
    let items = effective_items(*fill, *stroke, &node.appearance);
    if items.is_empty() {
        return Err(CommandError::Invalid("the node has no fills or strokes to expand".into()));
    }
    let path = path_of(subpaths);
    if path.elements().is_empty() {
        return Err(CommandError::Invalid("the node has no geometry".into()));
    }

    let piece = |name: String, subs: Vec<lamina_geom::SubPath>, color_fill: Fill| -> Node {
        let mut n = node.clone();
        n.id = NodeId::UNASSIGNED;
        n.parent = None;
        n.children = Vec::new();
        n.name = name;
        n.appearance = Appearance::default();
        n.bindings = Vec::new();
        n.kind = NodeKind::VectorPath { subpaths: subs, fill: Some(color_fill), stroke: None };
        n
    };

    let mut nodes = Vec::new();
    for item in items {
        let n = nodes.len() + 1;
        match item {
            AppearanceItem::Fill(f) => {
                nodes.push(piece(format!("{} fill {n}", node.name), subpaths.clone(), f));
            }
            AppearanceItem::Stroke(s) => {
                let geo = stroke_outline(&path, &s.spec(), DEFAULT_TOLERANCE);
                let paint = Fill { color: s.stroke.color, rule: FillRule::NonZero };
                if !geo.body.elements().is_empty() {
                    nodes.push(piece(format!("{} stroke {n}", node.name), bez_to_subpaths(&geo.body), paint));
                }
                if !geo.heads.elements().is_empty() {
                    nodes.push(piece(format!("{} arrowheads {n}", node.name), bez_to_subpaths(&geo.heads), paint));
                }
            }
        }
    }
    if nodes.is_empty() {
        return Err(CommandError::Invalid("expanding produced no geometry".into()));
    }
    let mut cmds: Vec<Box<dyn Command>> = vec![Box::new(RemoveNode::new(id))];
    for (k, n) in nodes.into_iter().enumerate() {
        cmds.push(Box::new(InsertNode::new(parent, index + k, n)));
    }
    Ok(Composite::new(cmds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deserialize_command, Document};
    use lamina_geom::primitives;
    use lamina_geom::kurbo::Rect;
    use lamina_scene::{AppearanceStroke, Rgba, Stroke};

    fn setup() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", lamina_scene::kurbo::Size::new(500.0, 500.0))).unwrap();
        let n = Node::vector_path("R", vec![primitives::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0))]);
        let id = d.graph.insert(board, 0, n).unwrap();
        (d, id)
    }

    fn red() -> Fill {
        Fill { color: Rgba::new(1.0, 0.0, 0.0, 1.0), rule: FillRule::NonZero }
    }

    #[test]
    fn set_and_reorder_are_undoable_and_serialise() {
        let (mut d, id) = setup();
        let before = d.graph.get(id).unwrap().clone();
        let mut a = Appearance::default();
        a.set_items(vec![
            AppearanceItem::Fill(red()),
            AppearanceItem::Stroke(AppearanceStroke::new(Stroke::new(Rgba::BLACK, 4.0))),
        ]);
        d.execute(Box::new(SetAppearance::new(id, a))).unwrap();
        d.execute(Box::new(ReorderAppearanceItem::new(id, 0, 1))).unwrap();
        assert!(matches!(d.graph.get(id).unwrap().appearance.items()[0], AppearanceItem::Stroke(_)));
        for rec in d.history.done().iter().map(|c| c.serialize()) {
            assert!(deserialize_command(&rec).is_ok());
        }
        assert!(d.execute(Box::new(ReorderAppearanceItem::new(id, 0, 5))).is_err());
        d.undo().unwrap();
        d.undo().unwrap();
        assert_eq!(d.graph.get(id).unwrap(), &before);
    }

    #[test]
    fn offset_is_one_undoable_step() {
        let (mut d, id) = setup();
        let before_len = d.graph.len();
        let cmd = offset_path_command(&d.graph, id, 10.0, Join::Miter, 4.0).unwrap();
        d.execute(Box::new(cmd)).unwrap();
        assert_eq!(d.graph.len(), before_len + 1);
        assert_eq!(d.history.done().len(), 1);
        d.undo().unwrap();
        assert_eq!(d.graph.len(), before_len);
        assert!(offset_path_command(&d.graph, id, f64::NAN, Join::Miter, 4.0).is_err());
        assert!(offset_path_command(&d.graph, id, -80.0, Join::Miter, 4.0).is_err());
    }

    #[test]
    fn expand_replaces_node_with_plain_paths_in_order_and_undoes() {
        let (mut d, id) = setup();
        let parent = d.graph.get(id).unwrap().parent.unwrap();
        let mut a = Appearance::default();
        a.set_items(vec![
            AppearanceItem::Fill(red()),
            AppearanceItem::Stroke(AppearanceStroke::new(Stroke::new(Rgba::BLACK, 4.0))),
        ]);
        d.execute(Box::new(SetAppearance::new(id, a))).unwrap();
        let before = d.graph.get(parent).unwrap().children.clone();
        let cmd = expand_appearance_command(&d.graph, id).unwrap();
        d.execute(Box::new(cmd)).unwrap();
        let kids = d.graph.get(parent).unwrap().children.clone();
        assert_eq!(kids.len(), 2);
        assert!(d.graph.get(id).is_none());
        for k in &kids {
            let n = d.graph.get(*k).unwrap();
            assert!(n.appearance == Appearance::default());
            assert!(matches!(n.kind, NodeKind::VectorPath { fill: Some(_), stroke: None, .. }));
        }
        d.undo().unwrap();
        assert_eq!(d.graph.get(parent).unwrap().children, before);
        assert!(d.graph.get(id).is_some());
        // A node with nothing to expand is rejected.
        let (d2, id2) = setup();
        assert!(expand_appearance_command(&d2.graph, id2).is_err());
    }
}
