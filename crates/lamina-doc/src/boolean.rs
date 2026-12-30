//! Boolean commands (Req 10).
//!
//! [`ApplyBoolean`] is one [`Command`] in both modes:
//! - non-destructive: sources stay and a result path with `GeometryOp::Boolean` is inserted;
//! - destructive: the result path replaces the sources (Divide yields one path per face).
//!
//! An empty result is reported as [`CommandError::Invalid`] with [`EMPTY_RESULT`] and the graph is
//! left untouched. [`recompute_booleans`] refreshes the cached geometry of non-destructive results
//! after their sources change (Req 10.2).

use lamina_geom::boolean::{boolean_shapes, BoolOp, FillRule};
use lamina_geom::kurbo::Affine;
use lamina_geom::{Anchor, SubPath};
use lamina_scene::{GeometryOp, Node, NodeId, NodeKind, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, rollback, Composite, InsertNode, RemoveNode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_APPLY_BOOLEAN: u16 = 301;

/// Message carried by the error returned when an operation yields nothing.
pub const EMPTY_RESULT: &str = "boolean result is empty";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BooleanMode {
    NonDestructive,
    Destructive,
}

#[derive(Serialize, Deserialize)]
struct Repr {
    op: BoolOp,
    sources: Vec<NodeId>,
    mode: BooleanMode,
    rule: FillRule,
    name: String,
    inner: Option<Vec<CommandRecord>>,
}

/// True if `e` is the empty-result report from [`ApplyBoolean`].
pub fn is_empty_result(e: &CommandError) -> bool {
    matches!(e, CommandError::Invalid(m) if m == EMPTY_RESULT)
}

fn transform_subpath(a: Affine, sp: &SubPath) -> SubPath {
    let anchors = sp
        .anchors
        .iter()
        .map(|an| {
            let p = a * an.pos;
            Anchor {
                pos: p,
                mode: an.mode,
                handle_in: a * (an.pos + an.handle_in) - p,
                handle_out: a * (an.pos + an.handle_out) - p,
            }
        })
        .collect();
    SubPath::new(anchors, sp.closed)
}

/// Sources' geometry in their shared parent space, in `sources` order.
fn operands(g: &SceneGraph, sources: &[NodeId]) -> Result<(NodeId, Vec<Vec<SubPath>>)> {
    let mut parent = None;
    let mut out = Vec::with_capacity(sources.len());
    for (i, id) in sources.iter().enumerate() {
        if sources[..i].contains(id) {
            return Err(CommandError::Invalid("duplicate boolean source".into()));
        }
        let n = g.get(*id).ok_or(CommandError::MissingNode(*id))?;
        let NodeKind::VectorPath { subpaths, .. } = &n.kind else {
            return Err(CommandError::Invalid("boolean sources must be vector paths".into()));
        };
        let p = n.parent.ok_or_else(|| CommandError::Invalid("the root cannot be a boolean source".into()))?;
        if *parent.get_or_insert(p) != p {
            return Err(CommandError::Invalid("boolean sources must share a parent".into()));
        }
        out.push(subpaths.iter().map(|s| transform_subpath(n.transform, s)).collect());
    }
    let parent = parent.ok_or_else(|| CommandError::Invalid("no boolean sources".into()))?;
    Ok((parent, out))
}

/// The shared parent and the sources' geometry in that parent's space, in `sources` order.
/// Fails unless every source is a vector path and all share one parent.
pub fn source_operands(g: &SceneGraph, sources: &[NodeId]) -> Result<(NodeId, Vec<Vec<SubPath>>)> {
    operands(g, sources)
}

/// Combine `sources` and apply the Boolean as one command.
pub struct ApplyBoolean {
    pub op: BoolOp,
    pub sources: Vec<NodeId>,
    pub mode: BooleanMode,
    pub rule: FillRule,
    pub name: String,
    inner: Option<Composite>,
}

impl ApplyBoolean {
    pub fn new(op: BoolOp, sources: Vec<NodeId>, mode: BooleanMode) -> Self {
        Self { op, sources, mode, rule: FillRule::NonZero, name: "Boolean".into(), inner: None }
    }

    pub fn from_record(rec: &CommandRecord) -> Result<Self> {
        let r: Repr = decode(rec)?;
        let inner = r.inner.as_deref().map(Composite::from_records).transpose()?;
        Ok(Self { op: r.op, sources: r.sources, mode: r.mode, rule: r.rule, name: r.name, inner })
    }

    fn build(&self, g: &mut SceneGraph) -> Result<Composite> {
        if self.sources.len() < 2 {
            return Err(CommandError::Invalid("a boolean needs at least two sources".into()));
        }
        let (parent, ops) = operands(g, &self.sources)?;
        let shapes = boolean_shapes(&ops, self.op, self.rule);
        if shapes.is_empty() {
            return Err(CommandError::Invalid(EMPTY_RESULT.into()));
        }
        let siblings = &g.get(parent).ok_or(CommandError::MissingNode(parent))?.children;
        let top = self
            .sources
            .iter()
            .filter_map(|s| siblings.iter().position(|c| c == s))
            .max()
            .ok_or_else(|| CommandError::Invalid("boolean sources are not attached".into()))?;
        let (fill, stroke) = match &g.get(self.sources[0]).map(|n| &n.kind) {
            Some(NodeKind::VectorPath { fill, stroke, .. }) => (*fill, *stroke),
            _ => (None, None),
        };
        let groups: Vec<Vec<SubPath>> = match (self.mode, self.op) {
            (BooleanMode::Destructive, BoolOp::Divide) => shapes,
            _ => vec![shapes.into_iter().flatten().collect()],
        };
        let mut inserts = Vec::with_capacity(groups.len());
        for (i, subpaths) in groups.into_iter().enumerate() {
            let mut node = Node::new(self.name.clone(), NodeKind::VectorPath { subpaths, fill, stroke });
            if self.mode == BooleanMode::NonDestructive {
                node.geometry_op = GeometryOp::Boolean { op: self.op, sources: self.sources.clone() };
            }
            inserts.push(InsertNode::new(parent, top + 1 + i, node));
        }
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        let mut fail = None;
        for mut ins in inserts {
            match ins.apply(g) {
                Ok(()) => cmds.push(Box::new(ins)),
                Err(e) => {
                    fail = Some(e);
                    break;
                }
            }
        }
        if fail.is_none() && self.mode == BooleanMode::Destructive {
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

impl Command for ApplyBoolean {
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
            KIND_APPLY_BOOLEAN,
            &Repr {
                op: self.op,
                sources: self.sources.clone(),
                mode: self.mode,
                rule: self.rule,
                name: self.name.clone(),
                inner: self.inner.as_ref().map(Composite::records),
            },
        )
    }
}

/// Recompute the cached geometry of one non-destructive Boolean node from its sources.
/// Returns `Ok(true)` if the cache changed. An empty result, missing sources or a non-Boolean
/// node leave the node as it was and return `Ok(false)`.
pub fn recompute_boolean(g: &mut SceneGraph, id: NodeId) -> Result<bool> {
    let node = g.get(id).ok_or(CommandError::MissingNode(id))?;
    let GeometryOp::Boolean { op, sources } = node.geometry_op.clone() else {
        return Ok(false);
    };
    let Some(inv) = (node.transform.is_finite() && node.transform.determinant().abs() > 1e-12).then_some(node.transform.inverse()) else {
        return Ok(false);
    };
    let Ok((_, ops)) = operands(g, &sources) else {
        return Ok(false);
    };
    let shapes = boolean_shapes(&ops, op, FillRule::NonZero);
    if shapes.is_empty() {
        return Ok(false);
    }
    let fresh: Vec<SubPath> = shapes.into_iter().flatten().map(|s| transform_subpath(inv, &s)).collect();
    let n = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    match &mut n.kind {
        NodeKind::VectorPath { subpaths, .. } if *subpaths != fresh => {
            *subpaths = fresh;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Recompute every non-destructive Boolean in the graph. Returns the nodes whose cache changed.
/// Results that feed other Booleans are refreshed in dependency order (bounded passes).
pub fn recompute_booleans(g: &mut SceneGraph) -> Vec<NodeId> {
    let ids: Vec<NodeId> = g
        .iter()
        .filter(|n| matches!(n.geometry_op, GeometryOp::Boolean { .. }))
        .map(|n| n.id)
        .collect();
    let mut changed = Vec::new();
    for _ in 0..ids.len().max(1) {
        let mut any = false;
        for id in &ids {
            if matches!(recompute_boolean(g, *id), Ok(true)) {
                any = true;
                if !changed.contains(id) {
                    changed.push(*id);
                }
            }
        }
        if !any {
            break;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_geom::boolean::filled_area;
    use lamina_geom::kurbo::{Rect, Size};
    use lamina_geom::primitives;
    use lamina_scene::{Fill, Rgba};

    fn setup() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mk = |r: Rect| {
            Node::new(
                "S",
                NodeKind::VectorPath {
                    subpaths: vec![primitives::rectangle(r)],
                    fill: Some(Fill { color: Rgba::BLACK, rule: Default::default() }),
                    stroke: None,
                },
            )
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
    fn destructive_replaces_sources_in_one_undoable_command() {
        let (mut d, board, a, b) = setup();
        let snap = |d: &Document| {
            (d.graph.get(board).unwrap().clone(), d.graph.get(a).unwrap().clone(), d.graph.get(b).unwrap().clone())
        };
        let before = snap(&d);
        d.execute(Box::new(ApplyBoolean::new(BoolOp::Union, vec![a, b], BooleanMode::Destructive))).unwrap();
        assert_eq!(d.history.done().len(), 1);
        let kids = d.graph.get(board).unwrap().children.clone();
        assert_eq!(kids.len(), 1);
        assert!((area_of(&d, kids[0]) - 175.0).abs() < 1e-6);
        let rec = d.history.done()[0].serialize();
        assert_eq!(rec.kind, KIND_APPLY_BOOLEAN);
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(snap(&d), before);
        d.redo().unwrap();
        assert_eq!(d.graph.get(board).unwrap().children.len(), 1);
    }

    #[test]
    fn non_destructive_keeps_sources_and_recomputes() {
        let (mut d, board, a, b) = setup();
        d.execute(Box::new(ApplyBoolean::new(BoolOp::Intersect, vec![a, b], BooleanMode::NonDestructive))).unwrap();
        let kids = d.graph.get(board).unwrap().children.clone();
        assert_eq!(kids.len(), 3);
        let res = kids[2];
        assert!(matches!(d.graph.get(res).unwrap().geometry_op, GeometryOp::Boolean { .. }));
        assert!((area_of(&d, res) - 25.0).abs() < 1e-6);
        // Move source b so the overlap grows, then recompute.
        d.graph.get_mut(b).unwrap().transform = Affine::translate((-5.0, -5.0));
        assert_eq!(recompute_booleans(&mut d.graph), vec![res]);
        assert!((area_of(&d, res) - 100.0).abs() < 1e-6);
        d.undo().unwrap();
        assert_eq!(d.graph.get(board).unwrap().children.len(), 2);
    }

    #[test]
    fn empty_result_is_reported_and_graph_unchanged() {
        let (mut d, _, a, b) = setup();
        d.graph.get_mut(b).unwrap().transform = Affine::translate((100.0, 100.0));
        let before = d.graph.clone();
        let err = d
            .execute(Box::new(ApplyBoolean::new(BoolOp::Intersect, vec![a, b], BooleanMode::Destructive)))
            .unwrap_err();
        assert!(is_empty_result(&err));
        assert_eq!(d.graph, before);
        assert!(!d.history.can_undo());
    }

    #[test]
    fn divide_destructive_makes_one_node_per_face_and_bad_input_fails() {
        let (mut d, board, a, b) = setup();
        d.execute(Box::new(ApplyBoolean::new(BoolOp::Divide, vec![a, b], BooleanMode::Destructive))).unwrap();
        assert_eq!(d.graph.get(board).unwrap().children.len(), 3);
        let (mut d2, board2, a2, _) = setup();
        let one = ApplyBoolean::new(BoolOp::Union, vec![a2], BooleanMode::Destructive);
        assert!(d2.execute(Box::new(one)).is_err());
        let not_path = ApplyBoolean::new(BoolOp::Union, vec![a2, board2], BooleanMode::Destructive);
        assert!(d2.execute(Box::new(not_path)).is_err());
    }
}
