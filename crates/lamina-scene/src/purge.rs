//! Reference purging (Req 6.4, 46.5): after nodes are deleted, every entity reference to them
//! is removed or cleared, and the changes are recorded so undo can put them back exactly.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{DocumentModel, Guide, Interaction};
use crate::types::SymbolId;
use crate::{ContentRef, MaskKind, Node, NodeId, NodeKind};
use crate::model::{CommentId, FlowId};
use kurbo::{Affine, Point};

/// A comment thread's pin state before it was orphaned.
#[derive(Clone, Debug, PartialEq)]
pub struct PinState {
    anchor: Option<NodeId>,
    x: f64,
    y: f64,
    orphaned: bool,
    last_world: Option<[f64; 2]>,
}

/// Everything [`purge_refs`] changed, sufficient for [`restore_refs`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PurgedRefs {
    interactions: Vec<(usize, Interaction)>,
    guides: Vec<(usize, Guide)>,
    flows: Vec<(FlowId, Option<NodeId>)>,
    comments: Vec<(CommentId, PinState)>,
    annotations: Vec<(usize, crate::Annotation)>,
    symbols: Vec<(SymbolId, Option<NodeId>)>,
    /// Pre-edit copies of surviving nodes whose fields pointed at a deleted node.
    nodes: Vec<Node>,
    /// Instances that still point at a deleted component. They are flagged, not changed.
    pub dangling_instances: Vec<NodeId>,
}

impl PurgedRefs {
    /// Whether anything was removed or cleared.
    pub fn is_empty(&self) -> bool {
        self.interactions.is_empty()
            && self.guides.is_empty()
            && self.flows.is_empty()
            && self.comments.is_empty()
            && self.annotations.is_empty()
            && self.symbols.is_empty()
            && self.nodes.is_empty()
    }
}

fn hits(set: &BTreeSet<NodeId>, id: NodeId) -> bool {
    set.contains(&id)
}

fn touches(it: &Interaction, removed: &BTreeSet<NodeId>) -> bool {
    hits(removed, it.source) || it.actions.iter().filter_map(|a| a.target()).any(|n| hits(removed, n))
}

/// Clear node-level fields that reference `removed`. Returns whether anything changed.
fn clear_node_refs(node: &mut Node, removed: &BTreeSet<NodeId>) -> bool {
    let mut changed = false;
    if node.mask.as_ref().is_some_and(|m| matches!(m.kind, MaskKind::Vector(n) if hits(removed, n))) {
        node.mask = None;
        changed = true;
    }
    match &mut node.kind {
        NodeKind::TextFrame { thread_next, .. } => {
            if thread_next.is_some_and(|n| hits(removed, n)) {
                *thread_next = None;
                changed = true;
            }
        }
        NodeKind::Page { parent_page, .. } => {
            if parent_page.is_some_and(|n| hits(removed, n)) {
                *parent_page = None;
                changed = true;
            }
        }
        NodeKind::SmartContainer { content, .. } => {
            if matches!(content, ContentRef::Node(n) if hits(removed, *n)) {
                *content = ContentRef::Empty;
                changed = true;
            }
        }
        NodeKind::Instance { slots, .. } => {
            for s in slots {
                if s.content.is_some_and(|n| hits(removed, n)) {
                    s.content = None;
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

/// Remove or clear every reference to the nodes in `removed`. Call it after the nodes have
/// been taken out of `model.graph`.
///
/// * Interactions whose source or target is removed are deleted (Req 46.5).
/// * Flow starts, comment anchors, guide scopes and symbol roots are cleared or deleted.
/// * Masks, text threads, parent pages, smart-container content and slot fills that point at a
///   removed node are cleared.
/// * Instances of a removed component are listed in [`PurgedRefs::dangling_instances`].
pub fn purge_refs(model: &mut DocumentModel, removed: &BTreeSet<NodeId>) -> PurgedRefs {
    purge_refs_with_worlds(model, removed, &BTreeMap::new())
}

/// Like [`purge_refs`], with the world transforms the removed nodes had (taken before they were
/// removed). A comment anchored to a removed node is orphaned: it keeps its position in the
/// world as a canvas point and is flagged (Req 50.4). Without a transform for its anchor, the
/// stored offset is kept as the position.
pub fn purge_refs_with_worlds(model: &mut DocumentModel, removed: &BTreeSet<NodeId>, worlds: &BTreeMap<NodeId, Affine>) -> PurgedRefs {
    let mut out = PurgedRefs::default();

    let old = std::mem::take(&mut model.interactions);
    for (i, it) in old.into_iter().enumerate() {
        if touches(&it, removed) {
            out.interactions.push((i, it));
        } else {
            model.interactions.push(it);
        }
    }

    let old = std::mem::take(&mut model.guides);
    for (i, g) in old.into_iter().enumerate() {
        if g.scope.is_some_and(|n| hits(removed, n)) {
            out.guides.push((i, g));
        } else {
            model.guides.push(g);
        }
    }

    let old = std::mem::take(&mut model.annotations);
    for (i, a) in old.into_iter().enumerate() {
        if hits(removed, a.anchor) {
            out.annotations.push((i, a));
        } else {
            model.annotations.push(a);
        }
    }

    for f in &mut model.flows {
        if f.start.is_some_and(|n| hits(removed, n)) {
            out.flows.push((f.id, f.start.take()));
        }
    }
    for c in &mut model.comments {
        if let Some(anchor) = c.anchor.filter(|n| hits(removed, *n)) {
            let prior = PinState { anchor: c.anchor, x: c.x, y: c.y, orphaned: c.orphaned, last_world: c.last_world };
            let at = worlds.get(&anchor).map_or(Point::new(c.x, c.y), |w| *w * Point::new(c.x, c.y));
            c.anchor = None;
            c.orphaned = true;
            c.last_world = Some([at.x, at.y]);
            c.x = at.x;
            c.y = at.y;
            out.comments.push((c.id, prior));
        }
    }
    for s in &mut model.symbols {
        if s.root.is_some_and(|n| hits(removed, n)) {
            out.symbols.push((s.id, s.root.take()));
        }
    }

    let ids: Vec<NodeId> = model.graph.iter().map(|n| n.id).collect();
    for id in ids {
        let Some(node) = model.graph.get_mut(id) else { continue };
        let before = node.clone();
        if clear_node_refs(node, removed) {
            out.nodes.push(before);
        }
        if let NodeKind::Instance { component, .. } = &node.kind {
            if hits(removed, *component) {
                out.dangling_instances.push(id);
            }
        }
    }
    out
}

/// Undo [`purge_refs`]. Restore the deleted nodes into the graph first.
pub fn restore_refs(model: &mut DocumentModel, purged: PurgedRefs) {
    for (i, it) in purged.interactions {
        model.interactions.insert(i.min(model.interactions.len()), it);
    }
    for (i, g) in purged.guides {
        model.guides.insert(i.min(model.guides.len()), g);
    }
    for (i, a) in purged.annotations {
        model.annotations.insert(i.min(model.annotations.len()), a);
    }
    for (id, start) in purged.flows {
        if let Some(f) = model.flows.iter_mut().find(|f| f.id == id) {
            f.start = start;
        }
    }
    for (id, p) in purged.comments {
        if let Some(c) = model.comments.iter_mut().find(|c| c.id == id) {
            (c.anchor, c.x, c.y, c.orphaned, c.last_world) = (p.anchor, p.x, p.y, p.orphaned, p.last_world);
        }
    }
    for (id, root) in purged.symbols {
        if let Some(s) = model.symbols.iter_mut().find(|s| s.id == id) {
            s.root = root;
        }
    }
    for n in purged.nodes {
        if let Some(slot) = model.graph.get_mut(n.id) {
            *slot = n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Trigger;
    use crate::{Node, NodeKind};
    use kurbo::Size;

    #[test]
    fn purge_then_restore_is_identity() {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let a = m.graph.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        let b = m.graph.insert(root, 1, Node::artboard("B", Size::new(10.0, 10.0))).unwrap();
        let keep = m.add_interaction(b, Trigger::Click, crate::Action::Back);
        m.add_interaction(b, Trigger::Click, crate::Action::NavigateTo(a));
        m.add_interaction(a, Trigger::Hover, crate::Action::Back);
        m.add_guide(crate::model::GuideAxis::Vertical, 5.0, Some(a));
        let sym = m.add_symbol("S", Some(a));
        let inst = m
            .graph
            .insert(b, 0, Node::new("i", NodeKind::Instance {
                component: a,
                variant: Default::default(),
                overrides: vec![],
                prop_values: vec![],
                slots: vec![],
            }))
            .unwrap();
        let before = m.clone();

        let removed: BTreeSet<NodeId> = [a].into();
        let st = m.graph.remove(a).unwrap();
        let purged = purge_refs(&mut m, &removed);
        assert_eq!(m.interactions.len(), 1);
        assert_eq!(m.interactions[0].id, keep);
        assert!(m.guides.is_empty());
        assert_eq!(m.symbols.iter().find(|s| s.id == sym).unwrap().root, None);
        assert_eq!(purged.dangling_instances, vec![inst]);

        m.graph.restore(st).unwrap();
        restore_refs(&mut m, purged);
        assert_eq!(m, before);
    }
}
