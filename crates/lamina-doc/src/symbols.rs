//! Symbol commands (Req 14). Definitions live in the scene graph (see
//! [`lamina_scene::symbols`]), so every command here is an undoable, serialisable graph edit.
//!
//! * [`create_symbol`]: selection becomes a definition and is replaced by an instance (14.1).
//! * Editing a definition's nodes with any ordinary command updates every instance (14.2).
//!   [`update_definition`] replaces a definition's content with copies of other nodes.
//! * [`set_instance_tint`] and [`set_instance_transform`] are per-instance overrides (14.3).
//! * [`reset_overrides`] restores instances to the definition (14.4).
//! * [`delete_symbol`] removes a definition and either detaches or deletes its instances (14.5).

use lamina_scene::kurbo::Affine;
use lamina_scene::symbols::{
    has_symbol_cycle, instances_of, library, master, override_transform, tint_color, with_transform_override,
    LIBRARY_ROLE, MASTER_ROLE,
};
use lamina_scene::{Node, NodeId, NodeKind, Rgba, SceneGraph, SymbolId};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::{CommandError, Result};

pub const KIND_SYMBOL_EDIT: u16 = 340;

/// What to do with instances when their symbol is deleted (Req 14.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeletePolicy {
    /// Replace each instance with a plain group holding a copy of the definition.
    Detach,
    /// Delete the instances together with the definition.
    DeleteInstances,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SymbolOp {
    /// Creates a definition from `nodes` and replaces them with one instance. Created ids:
    /// `[definition, instance]`.
    Create { nodes: Vec<NodeId>, name: String },
    /// Replaces the definition's content with copies of `nodes`.
    UpdateDefinition { symbol: SymbolId, nodes: Vec<NodeId> },
    Delete { symbol: SymbolId, policy: DeletePolicy },
    SetTint { instance: NodeId, tint: Option<Rgba> },
    SetTransformOverride { instance: NodeId, transform: Option<Affine> },
    ResetOverrides { instances: Vec<NodeId> },
}

pub type SymbolEdit = DiffEdit<SymbolOp>;

fn invalid(s: impl Into<String>) -> CommandError {
    CommandError::Invalid(s.into())
}

/// Creates a symbol from `nodes` (they must share a parent). After applying, `created()` is
/// `[definition, instance]` and the symbol id is `SymbolId(definition.0)`.
pub fn create_symbol(nodes: Vec<NodeId>, name: impl Into<String>) -> SymbolEdit {
    DiffEdit::new(SymbolOp::Create { nodes, name: name.into() })
}

pub fn update_definition(symbol: SymbolId, nodes: Vec<NodeId>) -> SymbolEdit {
    DiffEdit::new(SymbolOp::UpdateDefinition { symbol, nodes })
}

pub fn delete_symbol(symbol: SymbolId, policy: DeletePolicy) -> SymbolEdit {
    DiffEdit::new(SymbolOp::Delete { symbol, policy })
}

pub fn set_instance_tint(instance: NodeId, tint: Option<Rgba>) -> SymbolEdit {
    DiffEdit::new(SymbolOp::SetTint { instance, tint })
}

pub fn set_instance_transform(instance: NodeId, transform: Option<Affine>) -> SymbolEdit {
    DiffEdit::new(SymbolOp::SetTransformOverride { instance, transform })
}

pub fn reset_overrides(instances: Vec<NodeId>) -> SymbolEdit {
    DiffEdit::new(SymbolOp::ResetOverrides { instances })
}

/// Whether `id` is `ancestor` or lies inside it.
fn inside(g: &SceneGraph, ancestor: NodeId, id: NodeId) -> bool {
    g.is_ancestor_or_self(ancestor, id)
}

fn ensure_library(g: &mut SceneGraph) -> Result<NodeId> {
    if let Some(l) = library(g) {
        return Ok(l);
    }
    let mut section = Node::new("Symbols", NodeKind::Section { label: "Symbols".into(), collapsed: true });
    section.visible = false;
    section.a11y.role = Some(LIBRARY_ROLE.into());
    let at = g.get(g.root()).map_or(0, |r| r.children.len());
    Ok(g.insert(g.root(), at, section)?)
}

/// Deep copy of the subtree at `id` as a child of `parent` at `index`. Returns the new root id.
fn copy_subtree(g: &mut SceneGraph, id: NodeId, parent: NodeId, index: usize) -> Result<NodeId> {
    let src = g.get(id).ok_or(CommandError::MissingNode(id))?;
    let kids = src.children.clone();
    let mut node = src.clone();
    node.children.clear();
    node.parent = None;
    let new = g.insert(parent, index, node)?;
    for (i, k) in kids.into_iter().enumerate() {
        copy_subtree(g, k, new, i)?;
    }
    Ok(new)
}

/// Recolours a node's own paint with `tint` (keeping alpha).
fn tint_node(n: &mut Node, tint: Rgba) {
    if let NodeKind::VectorPath { fill, stroke, .. } = &mut n.kind {
        if let Some(f) = fill {
            f.color = tint_color(f.color, tint);
        }
        if let Some(s) = stroke {
            s.color = tint_color(s.color, tint);
        }
    }
    for f in &mut n.appearance.fills {
        f.color = tint_color(f.color, tint);
    }
    for s in &mut n.appearance.strokes {
        s.stroke.color = tint_color(s.stroke.color, tint);
    }
    for p in &mut n.appearance.patterns {
        p.color = tint_color(p.color, tint);
    }
}

fn tint_subtree(g: &mut SceneGraph, id: NodeId, tint: Rgba) {
    let kids = match g.get_mut(id) {
        Some(n) => {
            tint_node(n, tint);
            n.children.clone()
        }
        None => return,
    };
    for k in kids {
        tint_subtree(g, k, tint);
    }
}

fn instance_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut Node> {
    let n = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        Ok(n)
    } else {
        Err(invalid("node is not a symbol instance"))
    }
}

fn index_in_parent(g: &SceneGraph, id: NodeId) -> Result<(NodeId, usize)> {
    let p = g.get(id).and_then(|n| n.parent).ok_or(CommandError::MissingNode(id))?;
    let i = g
        .get(p)
        .and_then(|p| p.children.iter().position(|c| *c == id))
        .ok_or(CommandError::MissingNode(id))?;
    Ok((p, i))
}

fn create(g: &mut SceneGraph, nodes: &[NodeId], name: &str) -> Result<Vec<NodeId>> {
    if nodes.is_empty() {
        return Err(invalid("select at least one node to make a symbol"));
    }
    let mut parent = None;
    let mut sel: Vec<(usize, NodeId)> = Vec::new();
    for id in nodes {
        if sel.iter().any(|(_, s)| s == id) {
            continue;
        }
        let n = g.get(*id).ok_or(CommandError::MissingNode(*id))?;
        if n.kind.is_top_level() || *id == g.root() {
            return Err(invalid("artboards, pages and sections cannot become symbols"));
        }
        if library(g).is_some_and(|l| inside(g, l, *id)) {
            return Err(invalid("nodes of the symbol library cannot become symbols"));
        }
        let (p, i) = index_in_parent(g, *id)?;
        if *parent.get_or_insert(p) != p {
            return Err(invalid("the nodes of a symbol must share a parent"));
        }
        sel.push((i, *id));
    }
    let parent = parent.ok_or_else(|| invalid("no nodes"))?;
    for (_, a) in &sel {
        if sel.iter().any(|(_, b)| a != b && inside(g, *b, *a)) {
            return Err(invalid("a node and its descendant cannot both be selected"));
        }
    }
    sel.sort();
    let first = sel[0].0;
    let lib = ensure_library(g)?;
    let at = g.get(lib).map_or(0, |l| l.children.len());
    let mut m = Node::group(name);
    m.a11y.role = Some(MASTER_ROLE.into());
    let m = g.insert(lib, at, m)?;
    for (k, (_, id)) in sel.iter().enumerate() {
        g.reparent(*id, m, k)?;
    }
    let inst = Node::new(name, NodeKind::SymbolInstance { symbol: SymbolId(m.0), tint: None, overrides: vec![] });
    let inst = g.insert(parent, first, inst)?;
    Ok(vec![m, inst])
}

fn update(g: &mut SceneGraph, symbol: SymbolId, nodes: &[NodeId]) -> Result<Vec<NodeId>> {
    let m = master(g, symbol).ok_or_else(|| invalid("symbol does not exist"))?;
    if nodes.is_empty() {
        return Err(invalid("select at least one node"));
    }
    for id in nodes {
        g.get(*id).ok_or(CommandError::MissingNode(*id))?;
        if inside(g, m, *id) || library(g).is_some_and(|l| inside(g, l, *id)) {
            return Err(invalid("a definition cannot be updated from its own content"));
        }
        if g.get(*id).is_some_and(|n| n.kind.is_top_level()) {
            return Err(invalid("artboards, pages and sections cannot become symbols"));
        }
    }
    let old: Vec<NodeId> = g.get(m).map(|n| n.children.clone()).unwrap_or_default();
    for c in old {
        g.remove(c)?;
    }
    let mut made = Vec::new();
    for (i, id) in nodes.iter().enumerate() {
        made.push(copy_subtree(g, *id, m, i)?);
    }
    if has_symbol_cycle(g) {
        return Err(invalid("symbol edit would create a reference cycle"));
    }
    Ok(made)
}

fn delete(g: &mut SceneGraph, symbol: SymbolId, policy: DeletePolicy) -> Result<Vec<NodeId>> {
    let m = master(g, symbol).ok_or_else(|| invalid("symbol does not exist"))?;
    let mut created = Vec::new();
    for inst in instances_of(g, symbol) {
        if !g.contains(inst) {
            continue;
        }
        if policy == DeletePolicy::Detach {
            let (p, i) = index_in_parent(g, inst)?;
            let n = g.get(inst).ok_or(CommandError::MissingNode(inst))?.clone();
            let NodeKind::SymbolInstance { tint, overrides, .. } = &n.kind else { continue };
            let mut grp = Node::group(n.name.clone());
            grp.transform = n.transform * override_transform(overrides);
            grp.visible = n.visible;
            grp.locked = n.locked;
            grp.opacity = n.opacity;
            grp.fill_opacity = n.fill_opacity;
            grp.blend = n.blend;
            let grp = g.insert(p, i, grp)?;
            let kids: Vec<NodeId> = g.get(m).map(|x| x.children.clone()).unwrap_or_default();
            for (k, c) in kids.into_iter().enumerate() {
                let copy = copy_subtree(g, c, grp, k)?;
                if let Some(t) = tint {
                    tint_subtree(g, copy, *t);
                }
            }
            created.push(grp);
        }
        g.remove(inst)?;
    }
    g.remove(m)?;
    // An empty library is removed so documents without symbols carry no extra node.
    if let Some(l) = library(g) {
        if g.get(l).is_some_and(|n| n.children.is_empty()) {
            g.remove(l)?;
        }
    }
    Ok(created)
}

impl GraphOp for SymbolOp {
    const KIND: u16 = KIND_SYMBOL_EDIT;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        match self {
            SymbolOp::Create { nodes, name } => create(g, nodes, name),
            SymbolOp::UpdateDefinition { symbol, nodes } => update(g, *symbol, nodes),
            SymbolOp::Delete { symbol, policy } => delete(g, *symbol, *policy),
            SymbolOp::SetTint { instance, tint } => {
                if let Some(t) = tint {
                    if ![t.r, t.g, t.b, t.a].iter().all(|c| c.is_finite()) {
                        return Err(invalid("tint must be finite"));
                    }
                }
                if let NodeKind::SymbolInstance { tint: slot, .. } = &mut instance_mut(g, *instance)?.kind {
                    *slot = *tint;
                }
                Ok(vec![])
            }
            SymbolOp::SetTransformOverride { instance, transform } => {
                if let Some(t) = transform {
                    if !t.as_coeffs().iter().all(|c| c.is_finite()) {
                        return Err(invalid("transform must be finite"));
                    }
                }
                if let NodeKind::SymbolInstance { overrides, .. } = &mut instance_mut(g, *instance)?.kind {
                    *overrides = with_transform_override(overrides, *transform);
                }
                Ok(vec![])
            }
            SymbolOp::ResetOverrides { instances } => {
                for id in instances {
                    if let NodeKind::SymbolInstance { tint, overrides, .. } = &mut instance_mut(g, *id)?.kind {
                        *tint = None;
                        overrides.clear();
                    }
                }
                Ok(vec![])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document};
    use lamina_geom::kurbo::{Point, Rect, Size};
    use lamina_geom::{primitives, SubPath};
    use lamina_scene::symbols::{resolve_instance, symbol_defs};
    use lamina_scene::{Fill, Rgba};

    fn rect_node(name: &str, r: Rect) -> Node {
        Node::new(
            name,
            NodeKind::VectorPath {
                subpaths: vec![primitives::rectangle(r)],
                fill: Some(Fill { color: Rgba::new(1.0, 0.0, 0.0, 0.8), rule: Default::default() }),
                stroke: None,
            },
        )
    }

    fn setup() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        let a = d.graph.insert(ab, 0, rect_node("a", Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let b = d.graph.insert(ab, 1, rect_node("b", Rect::new(20.0, 0.0, 30.0, 10.0))).unwrap();
        (d, ab, a, b)
    }

    fn make(d: &mut Document, nodes: Vec<NodeId>) -> (SymbolId, NodeId, NodeId) {
        let mut cmd = create_symbol(nodes, "Logo");
        cmd.apply(&mut d.graph).unwrap();
        let (m, i) = (cmd.created()[0], cmd.created()[1]);
        d.history = crate::History::from_parts(vec![Box::new(cmd)], vec![]);
        (SymbolId(m.0), m, i)
    }

    fn pts(sps: &[SubPath]) -> Vec<Point> {
        sps.iter().flat_map(|s| s.anchors.iter().map(|a| a.pos)).collect()
    }

    #[test]
    fn create_replaces_selection_with_an_instance_and_undoes() {
        let (mut d, ab, a, b) = setup();
        let before = d.graph.clone();
        let (sym, m, inst) = make(&mut d, vec![a, b]);
        assert_eq!(d.graph.get(ab).unwrap().children, vec![inst]);
        assert_eq!(symbol_defs(&d.graph).len(), 1);
        assert_eq!(d.graph.get(m).unwrap().children, vec![a, b]);
        // The instance draws exactly where the selection was.
        let got = pts(&resolve_instance(&d.graph, inst).unwrap());
        let want: Vec<Point> = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (20.0, 0.0), (30.0, 0.0), (30.0, 10.0), (20.0, 10.0)]
            .iter()
            .map(|(x, y)| Point::new(*x, *y))
            .collect();
        assert_eq!(got.len(), want.len());
        assert!(want.iter().all(|w| got.iter().any(|g| (*g - *w).hypot() < 1e-9)));
        assert_eq!(sym, SymbolId(m.0));
        d.undo().unwrap();
        assert_eq!(d.graph.iter().cloned().collect::<Vec<_>>(), before.iter().cloned().collect::<Vec<_>>());
        d.redo().unwrap();
        assert_eq!(d.graph.get(ab).unwrap().children, vec![inst]);
    }

    #[test]
    fn editing_the_definition_updates_every_instance() {
        let (mut d, ab, a, _) = setup();
        let (sym, m, i1) = make(&mut d, vec![a]);
        let mut second = Node::new("2", NodeKind::SymbolInstance { symbol: sym, tint: None, overrides: vec![] });
        second.transform = Affine::translate((100.0, 0.0));
        let i2 = d.graph.insert(ab, 1, second).unwrap();
        // Edit the master's node with an ordinary command.
        d.execute(Box::new(crate::SetTransform::new(a, Affine::translate((0.0, 5.0))))).unwrap();
        for (inst, dx) in [(i1, 0.0), (i2, 100.0)] {
            let p = pts(&resolve_instance(&d.graph, inst).unwrap());
            assert!(p.iter().any(|q| (*q - Point::new(dx, 5.0)).hypot() < 1e-9));
        }
        // Updating from other nodes replaces the content for all instances.
        let c = d.graph.insert(ab, 2, rect_node("c", Rect::new(0.0, 0.0, 4.0, 4.0))).unwrap();
        d.execute(Box::new(update_definition(sym, vec![c]))).unwrap();
        assert_eq!(d.graph.get(m).unwrap().children.len(), 1);
        assert_eq!(pts(&resolve_instance(&d.graph, i2).unwrap()).len(), 4);
        d.undo().unwrap();
        assert_eq!(d.graph.get(m).unwrap().children, vec![a]);
    }

    #[test]
    fn overrides_apply_per_instance_and_reset_restores_the_definition() {
        let (mut d, ab, a, _) = setup();
        let (sym, _, i1) = make(&mut d, vec![a]);
        let i2 = d
            .graph
            .insert(ab, 1, Node::new("2", NodeKind::SymbolInstance { symbol: sym, tint: None, overrides: vec![] }))
            .unwrap();
        let plain = pts(&resolve_instance(&d.graph, i1).unwrap());
        d.execute(Box::new(set_instance_transform(i1, Some(Affine::translate((7.0, 0.0)))))).unwrap();
        d.execute(Box::new(set_instance_tint(i1, Some(Rgba::new(0.0, 0.0, 1.0, 1.0))))).unwrap();
        let moved = pts(&resolve_instance(&d.graph, i1).unwrap());
        assert!((moved[0] - plain[0] - lamina_geom::kurbo::Vec2::new(7.0, 0.0)).hypot() < 1e-9);
        assert_eq!(pts(&resolve_instance(&d.graph, i2).unwrap()), plain, "other instances are unaffected");
        d.execute(Box::new(reset_overrides(vec![i1]))).unwrap();
        assert_eq!(pts(&resolve_instance(&d.graph, i1).unwrap()), plain);
        assert!(matches!(&d.graph.get(i1).unwrap().kind, NodeKind::SymbolInstance { tint: None, overrides, .. } if overrides.is_empty()));
        d.undo().unwrap();
        assert!(matches!(&d.graph.get(i1).unwrap().kind, NodeKind::SymbolInstance { tint: Some(_), .. }));
        assert!(d.execute(Box::new(set_instance_tint(a, None))).is_err());
        assert!(d.execute(Box::new(set_instance_transform(i1, Some(Affine::translate((f64::NAN, 0.0)))))).is_err());
    }

    #[test]
    fn delete_detaches_or_deletes_instances() {
        for policy in [DeletePolicy::Detach, DeletePolicy::DeleteInstances] {
            let (mut d, ab, a, b) = setup();
            let (sym, _, i1) = make(&mut d, vec![a]);
            d.execute(Box::new(set_instance_tint(i1, Some(Rgba::new(0.0, 1.0, 0.0, 1.0))))).unwrap();
            d.execute(Box::new(set_instance_transform(i1, Some(Affine::translate((5.0, 0.0)))))).unwrap();
            let before = d.graph.clone();
            d.execute(Box::new(delete_symbol(sym, policy))).unwrap();
            assert!(symbol_defs(&d.graph).is_empty() && library(&d.graph).is_none());
            let kids = d.graph.get(ab).unwrap().children.clone();
            match policy {
                DeletePolicy::DeleteInstances => assert_eq!(kids, vec![b]),
                DeletePolicy::Detach => {
                    assert_eq!(kids.len(), 2);
                    let g = d.graph.get(kids[0]).unwrap();
                    assert_eq!(g.transform, Affine::translate((5.0, 0.0)));
                    let copy = d.graph.get(g.children[0]).unwrap();
                    assert!(matches!(&copy.kind, NodeKind::VectorPath { fill: Some(f), .. } if f.color == Rgba::new(0.0, 1.0, 0.0, 0.8)));
                }
            }
            d.undo().unwrap();
            assert_eq!(d.graph.iter().cloned().collect::<Vec<_>>(), before.iter().cloned().collect::<Vec<_>>());
        }
    }

    #[test]
    fn invalid_requests_are_rejected_without_changes() {
        let (mut d, ab, a, b) = setup();
        let g = d.graph.insert(ab, 2, Node::group("g")).unwrap();
        let inner = d.graph.insert(g, 0, rect_node("i", Rect::new(0.0, 0.0, 1.0, 1.0))).unwrap();
        let before = d.graph.clone();
        assert!(d.execute(Box::new(create_symbol(vec![], "x"))).is_err());
        assert!(d.execute(Box::new(create_symbol(vec![ab], "x"))).is_err());
        assert!(d.execute(Box::new(create_symbol(vec![a, NodeId(999)], "x"))).is_err());
        assert!(d.execute(Box::new(delete_symbol(SymbolId(a.0), DeletePolicy::Detach))).is_err());
        assert!(d.execute(Box::new(create_symbol(vec![b, inner], "x"))).is_err());
        assert!(d.execute(Box::new(create_symbol(vec![g, inner], "x"))).is_err());
        assert_eq!(d.graph, before);
        assert!(!d.history.can_undo());
    }

    #[test]
    fn a_definition_cannot_contain_itself() {
        let (mut d, ab, a, _) = setup();
        let (sym, _, i1) = make(&mut d, vec![a]);
        // Updating the definition from a group that holds an instance of itself is a cycle.
        let g = d.graph.insert(ab, 1, Node::group("g")).unwrap();
        d.graph
            .insert(g, 0, Node::new("self", NodeKind::SymbolInstance { symbol: sym, tint: None, overrides: vec![] }))
            .unwrap();
        let before = d.graph.clone();
        assert!(d.execute(Box::new(update_definition(sym, vec![g]))).is_err());
        assert_eq!(d.graph, before);
        assert!(d.graph.get(i1).is_some());
    }

    #[test]
    fn records_round_trip_through_deserialize_command() {
        let (mut d, _, a, _) = setup();
        let (_, _, i1) = make(&mut d, vec![a]);
        d.execute(Box::new(set_instance_tint(i1, Some(Rgba::BLACK)))).unwrap();
        let rec = d.history.done()[1].serialize();
        assert_eq!(rec.kind, KIND_SYMBOL_EDIT);
        let mut cmd = crate::deserialize_command(&rec).unwrap();
        cmd.revert(&mut d.graph).unwrap();
        assert!(matches!(&d.graph.get(i1).unwrap().kind, NodeKind::SymbolInstance { tint: None, .. }));
    }
}
