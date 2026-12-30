//! Smart Container commands (Req 26).
//!
//! * [`CreateSmartContainer`] adds a container with its content and optional warp.
//! * [`ReplaceContent`] swaps the content only, so the filter stack, warp and lighting stay
//!   (Req 26.3). It is one undoable command.
//! * [`SetPerspectiveWarp`] sets or clears the four-corner warp.
//!
//! Sub-document edits need no command of their own: the container refers to the node, so
//! [`containers_showing`] tells the renderer which containers to redraw (Req 26.4).
//! [`missing_links`] lists containers whose linked file is gone, for Preflight (Req 26.5).

use lamina_scene::kurbo::Affine;
use lamina_scene::{ContentRef, Node, NodeId, NodeKind, PerspectiveWarp, SceneGraph, SmartFilter};
use serde::{Deserialize, Serialize};

use crate::diff::{DiffEdit, GraphOp};
use crate::{CommandError, Result};

pub const KIND_CREATE_SMART_CONTAINER: u16 = 400;
pub const KIND_REPLACE_CONTENT: u16 = 401;
pub const KIND_SET_PERSPECTIVE_WARP: u16 = 402;

fn bad(s: &str) -> CommandError {
    CommandError::Invalid(s.into())
}

fn convex(q: &[(f64, f64); 4]) -> bool {
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let s: Vec<f64> = (0..4).map(|i| cross(q[i], q[(i + 1) % 4], q[(i + 2) % 4])).collect();
    s.iter().all(|v| *v > 1e-9) || s.iter().all(|v| *v < -1e-9)
}

fn check_warp(w: &PerspectiveWarp) -> Result<()> {
    let q = w.corners;
    if !q.iter().all(|p| p.0.is_finite() && p.1.is_finite()) {
        return Err(bad("warp corners must be finite"));
    }
    if !convex(&q) {
        return Err(bad("the warp quad must be convex"));
    }
    Ok(())
}

fn check_content(g: &SceneGraph, container: Option<NodeId>, c: &ContentRef) -> Result<()> {
    match c {
        ContentRef::Empty => Ok(()),
        ContentRef::Blob(b) if b.0.is_empty() => Err(bad("the content needs a blob reference")),
        ContentRef::Linked(p) if p.is_empty() => Err(bad("the content needs a file path")),
        ContentRef::Node(n) => {
            if g.get(*n).is_none() {
                return Err(CommandError::MissingNode(*n));
            }
            // A container may not show itself or something inside itself.
            if let Some(me) = container {
                if *n == me || is_ancestor(g, me, *n) || is_ancestor(g, *n, me) {
                    return Err(bad("a container cannot hold itself"));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// True when `anc` is a proper ancestor of `n`.
fn is_ancestor(g: &SceneGraph, anc: NodeId, n: NodeId) -> bool {
    let mut cur = g.get(n).and_then(|x| x.parent);
    while let Some(p) = cur {
        if p == anc {
            return true;
        }
        cur = g.get(p).and_then(|x| x.parent);
    }
    false
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateSmartContainerOp {
    pub parent: NodeId,
    pub index: usize,
    pub name: String,
    pub content: ContentRef,
    pub filters: Vec<SmartFilter>,
    pub warp: Option<PerspectiveWarp>,
    pub transform: Affine,
}

/// Adds a smart container. After applying, `created()` is `[container]`.
pub type CreateSmartContainer = DiffEdit<CreateSmartContainerOp>;

pub fn create_smart_container(
    parent: NodeId,
    index: usize,
    name: impl Into<String>,
    content: ContentRef,
    warp: Option<PerspectiveWarp>,
    transform: Affine,
) -> CreateSmartContainer {
    DiffEdit::new(CreateSmartContainerOp { parent, index, name: name.into(), content, filters: Vec::new(), warp, transform })
}

impl GraphOp for CreateSmartContainerOp {
    const KIND: u16 = KIND_CREATE_SMART_CONTAINER;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        if g.get(self.parent).is_none() {
            return Err(CommandError::MissingNode(self.parent));
        }
        if !self.transform.as_coeffs().iter().all(|c| c.is_finite()) {
            return Err(bad("the transform must be finite"));
        }
        check_content(g, None, &self.content)?;
        if let ContentRef::Node(n) = &self.content {
            if *n == self.parent || is_ancestor(g, *n, self.parent) {
                return Err(bad("a container cannot show its own parent"));
            }
        }
        if let Some(w) = &self.warp {
            check_warp(w)?;
        }
        let mut node = Node::new(
            self.name.clone(),
            NodeKind::SmartContainer { content: self.content.clone(), filters: self.filters.clone(), warp: self.warp },
        );
        node.transform = self.transform;
        Ok(vec![g.insert(self.parent, self.index, node)?])
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplaceContentOp {
    pub node: NodeId,
    pub content: ContentRef,
}

/// Swaps a container's content, keeping its filters and warp.
pub type ReplaceContent = DiffEdit<ReplaceContentOp>;

pub fn replace_content(node: NodeId, content: ContentRef) -> ReplaceContent {
    DiffEdit::new(ReplaceContentOp { node, content })
}

fn container_mut(g: &mut SceneGraph, id: NodeId) -> Result<&mut Node> {
    let n = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    if matches!(n.kind, NodeKind::SmartContainer { .. }) {
        Ok(n)
    } else {
        Err(bad("the node is not a smart container"))
    }
}

impl GraphOp for ReplaceContentOp {
    const KIND: u16 = KIND_REPLACE_CONTENT;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        container_mut(g, self.node)?;
        check_content(g, Some(self.node), &self.content)?;
        if let NodeKind::SmartContainer { content, .. } = &mut container_mut(g, self.node)?.kind {
            *content = self.content.clone();
        }
        Ok(Vec::new())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetPerspectiveWarpOp {
    pub node: NodeId,
    pub warp: Option<PerspectiveWarp>,
}

/// Sets or clears a container's perspective warp.
pub type SetPerspectiveWarp = DiffEdit<SetPerspectiveWarpOp>;

pub fn set_perspective_warp(node: NodeId, warp: Option<PerspectiveWarp>) -> SetPerspectiveWarp {
    DiffEdit::new(SetPerspectiveWarpOp { node, warp })
}

impl GraphOp for SetPerspectiveWarpOp {
    const KIND: u16 = KIND_SET_PERSPECTIVE_WARP;

    fn perform(&self, g: &mut SceneGraph) -> Result<Vec<NodeId>> {
        if let Some(w) = &self.warp {
            check_warp(w)?;
        }
        if let NodeKind::SmartContainer { warp, .. } = &mut container_mut(g, self.node)?.kind {
            *warp = self.warp;
        }
        Ok(Vec::new())
    }
}

/// Containers that show `edited` as a sub-document, or something inside it. Redraw these
/// after an edit to `edited` (Req 26.4).
pub fn containers_showing(g: &SceneGraph, edited: NodeId) -> Vec<NodeId> {
    g.iter()
        .filter_map(|n| match &n.kind {
            NodeKind::SmartContainer { content: ContentRef::Node(c), .. }
                if *c == edited || is_ancestor(g, *c, edited) =>
            {
                Some(n.id)
            }
            _ => None,
        })
        .collect()
}

/// Containers whose linked file is missing. `exists` tests a path. Preflight flags these
/// (Req 26.5).
pub fn missing_links(g: &SceneGraph, exists: impl Fn(&str) -> bool) -> Vec<NodeId> {
    g.iter()
        .filter_map(|n| match &n.kind {
            NodeKind::SmartContainer { content: ContentRef::Linked(p), .. } if !exists(p) => Some(n.id),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use lamina_scene::kurbo::Size;
    use lamina_scene::BlobRef;

    fn quad() -> PerspectiveWarp {
        PerspectiveWarp { corners: [(0.0, 0.0), (100.0, 10.0), (90.0, 80.0), (5.0, 70.0)] }
    }

    fn setup() -> (SceneGraph, NodeId) {
        let mut g = SceneGraph::new();
        let root = g.root();
        let ab = g.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        (g, ab)
    }

    #[test]
    fn replace_keeps_warp_and_filters_and_undoes() {
        let (mut g, ab) = setup();
        let mut c = create_smart_container(ab, 0, "Mock", ContentRef::Blob(BlobRef("a".into())), Some(quad()), Affine::IDENTITY);
        c.apply(&mut g).unwrap();
        let id = c.created()[0];
        // Give it a filter through the node directly, as the filter stack editor will.
        if let NodeKind::SmartContainer { filters, .. } = &mut g.get_mut(id).unwrap().kind {
            filters.push(SmartFilter { name: "blur".into(), enabled: true, spec: None });
        }
        let before = g.get(id).unwrap().kind.clone();
        let mut r = replace_content(id, ContentRef::Linked("b.png".into()));
        r.apply(&mut g).unwrap();
        let NodeKind::SmartContainer { content, filters, warp } = &g.get(id).unwrap().kind else { panic!() };
        assert_eq!(content, &ContentRef::Linked("b.png".into()));
        assert_eq!((filters.len(), *warp), (1, Some(quad())));
        r.revert(&mut g).unwrap();
        assert_eq!(g.get(id).unwrap().kind, before);
        let mut copy = ReplaceContent::from_record(&r.serialize()).unwrap();
        copy.apply(&mut g).unwrap();
        assert!(crate::deserialize_command(&r.serialize()).is_ok());
    }

    #[test]
    fn warp_validation_and_clear() {
        let (mut g, ab) = setup();
        let mut c = create_smart_container(ab, 0, "M", ContentRef::Empty, None, Affine::IDENTITY);
        c.apply(&mut g).unwrap();
        let id = c.created()[0];
        let bow = PerspectiveWarp { corners: [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)] };
        assert!(set_perspective_warp(id, Some(bow)).apply(&mut g).is_err());
        let mut s = set_perspective_warp(id, Some(quad()));
        s.apply(&mut g).unwrap();
        s.revert(&mut g).unwrap();
        assert!(matches!(g.get(id).unwrap().kind, NodeKind::SmartContainer { warp: None, .. }));
        assert!(set_perspective_warp(ab, None).apply(&mut g).is_err());
    }

    #[test]
    fn rejects_self_reference_and_missing_nodes() {
        let (mut g, ab) = setup();
        assert!(create_smart_container(ab, 0, "M", ContentRef::Node(ab), None, Affine::IDENTITY).apply(&mut g).is_err());
        let mut c = create_smart_container(ab, 0, "M", ContentRef::Empty, None, Affine::IDENTITY);
        c.apply(&mut g).unwrap();
        let id = c.created()[0];
        // The container sits inside `ab`, which it now shows: that is a cycle.
        assert!(replace_content(id, ContentRef::Node(ab)).apply(&mut g).is_err());
        assert!(replace_content(id, ContentRef::Node(NodeId(999))).apply(&mut g).is_err());
    }

    #[test]
    fn sub_document_edits_and_missing_links_are_found() {
        let (mut g, ab) = setup();
        let root = g.root();
        let sub = g.insert(root, 1, Node::artboard("Sub", Size::new(50.0, 50.0))).unwrap();
        let inner = g.insert(sub, 0, Node::new("n", NodeKind::Group)).unwrap();
        let mut a = create_smart_container(ab, 0, "A", ContentRef::Node(sub), None, Affine::IDENTITY);
        let mut b = create_smart_container(ab, 1, "B", ContentRef::Linked("gone.png".into()), None, Affine::IDENTITY);
        a.apply(&mut g).unwrap();
        b.apply(&mut g).unwrap();
        assert_eq!(containers_showing(&g, inner), vec![a.created()[0]]);
        assert!(containers_showing(&g, ab).is_empty());
        assert_eq!(missing_links(&g, |_| false), vec![b.created()[0]]);
        assert!(missing_links(&g, |_| true).is_empty());
    }
}
