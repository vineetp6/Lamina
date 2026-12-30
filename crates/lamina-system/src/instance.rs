//! Instance resolution (Req 43.1, 43.2, 43.3).
//!
//! Resolution copies the component subtree, applies the variant selection, then component
//! properties, slot fills and finally the instance's overrides. Nested instances resolve
//! recursively, to a depth of [`MAX_DEPTH`], and a component that contains itself is an error.

use std::collections::BTreeMap;

use lamina_scene::{
    apply_node_property, override_key, split_override_key, Node, NodeId, NodeKind, Override, PropValue, SceneGraph,
    SlotFill, VariantSel,
};

use crate::component::{join_path, segments, RNode, ResolveError, MAX_DEPTH};
use crate::{props, slots, variant};

/// What an instance (or a bare component preview) asks of its component.
struct Spec<'a> {
    component: NodeId,
    variant: &'a VariantSel,
    overrides: &'a [Override],
    props: &'a [PropValue],
    fills: &'a [SlotFill],
}

pub(crate) struct Resolver<'a> {
    g: &'a SceneGraph,
    /// Components being expanded, outermost first.
    stack: Vec<NodeId>,
}

/// A copy of `n` without links to other nodes.
fn detached(n: &Node) -> Node {
    let mut c = n.clone();
    c.parent = None;
    c.children.clear();
    c
}

/// The instance as the root of its resolved tree: a group that keeps its own transform and
/// appearance.
fn group_of(n: &Node) -> Node {
    let mut c = detached(n);
    c.kind = NodeKind::Group;
    c
}

impl<'a> Resolver<'a> {
    pub(crate) fn new(g: &'a SceneGraph) -> Self {
        Self { g, stack: Vec::new() }
    }

    pub(crate) fn name_of(&self, id: NodeId) -> Option<&'a str> {
        self.g.get(id).map(|n| n.name.as_str())
    }

    fn expand(&mut self, root: Node, spec: &Spec) -> Result<RNode, ResolveError> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(ResolveError::DepthExceeded);
        }
        if self.stack.contains(&spec.component) {
            return Err(ResolveError::Cycle(spec.component));
        }
        self.stack.push(spec.component);
        let out = self.expand_inner(root, spec);
        self.stack.pop();
        out
    }

    fn expand_inner(&mut self, root: Node, spec: &Spec) -> Result<RNode, ResolveError> {
        let g = self.g;
        let comp = g
            .get(spec.component)
            .ok_or(ResolveError::MissingComponent(spec.component))?;
        let NodeKind::Component { variants, props: defs, slots: slot_defs } = &comp.kind else {
            return Err(ResolveError::MissingComponent(spec.component));
        };

        // Copy the component subtree for the chosen variant.
        let ids = variant::content_ids(g, spec.component, variants, spec.variant);
        let swaps = props::swaps(defs, spec.props);
        let names = ids.iter().filter_map(|id| g.get(*id)).map(|n| n.name.as_str());
        let segs = segments(names);
        let mut children = Vec::with_capacity(ids.len());
        for (id, seg) in ids.iter().filter(|id| g.contains(**id)).zip(&segs) {
            children.extend(self.build(*id, seg, &swaps)?);
        }
        let mut tree = RNode { path: String::new(), node: root, children };

        props::apply(&mut tree, defs, spec.props);

        // Fills belong to the instance's context, so the component itself may appear in them.
        let me = self.stack.pop();
        let filled = slots::apply(self, &mut tree, slot_defs, spec.fills);
        self.stack.extend(me);
        filled?;

        for o in spec.overrides {
            let Some((path, property)) = split_override_key(&o.path) else { continue };
            if let Some(n) = tree.find_mut(path) {
                // A stale override (its property or target no longer fits) is skipped.
                let _ = apply_node_property(&mut n.node, property, &o.value);
            }
        }
        Ok(tree)
    }

    /// Copy the source node `id` and its subtree to `path`, expanding instances.
    pub(crate) fn build(
        &mut self,
        id: NodeId,
        path: &str,
        swaps: &BTreeMap<String, NodeId>,
    ) -> Result<Option<RNode>, ResolveError> {
        let g = self.g;
        let Some(node) = g.get(id) else { return Ok(None) };
        if let NodeKind::Instance { component, variant, overrides, prop_values, slots } = &node.kind {
            let spec = Spec {
                component: swaps.get(path).copied().unwrap_or(*component),
                variant,
                overrides,
                props: prop_values,
                fills: slots,
            };
            let mut r = self.expand(group_of(node), &spec)?;
            r.prefix_paths(path);
            return Ok(Some(r));
        }
        let kids: Vec<&Node> = node.children.iter().filter_map(|c| g.get(*c)).collect();
        let segs = segments(kids.iter().map(|k| k.name.as_str()));
        let mut children = Vec::with_capacity(kids.len());
        for (k, seg) in kids.iter().zip(&segs) {
            children.extend(self.build(k.id, &join_path(path, seg), swaps)?);
        }
        Ok(Some(RNode { path: path.to_string(), node: detached(node), children }))
    }
}

/// Resolve the Instance node `id` to the tree it draws. The root carries the instance's own
/// transform, opacity and so on; its children are the component's content.
pub fn resolve_instance(g: &SceneGraph, id: NodeId) -> Result<RNode, ResolveError> {
    let node = g.get(id).ok_or(ResolveError::NotAnInstance(id))?;
    let NodeKind::Instance { component, variant, overrides, prop_values, slots } = &node.kind else {
        return Err(ResolveError::NotAnInstance(id));
    };
    let spec = Spec { component: *component, variant, overrides, props: prop_values, fills: slots };
    Resolver::new(g).expand(group_of(node), &spec)
}

/// Resolve a component with the given variant and its default properties, no overrides and no
/// slot fills. This is what its instances look like before any edit; the visual diff compares
/// two of these.
pub fn resolve_component(g: &SceneGraph, component: NodeId, variant: &VariantSel) -> Result<RNode, ResolveError> {
    let node = g.get(component).ok_or(ResolveError::MissingComponent(component))?;
    let spec = Spec { component, variant, overrides: &[], props: &[], fills: &[] };
    Resolver::new(g).expand(group_of(node), &spec)
}

/// The override entry for `(path, property)`.
pub fn find_override<'a>(overrides: &'a [Override], path: &str, property: &str) -> Option<&'a Override> {
    let key = override_key(path, property);
    overrides.iter().find(|o| o.path == key)
}
