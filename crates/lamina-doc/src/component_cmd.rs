//! Component and Instance edits (Req 43).
//!
//! All of these are [`ModelCommand`]s because creating or changing an instance must be checked
//! for reference cycles, and that needs the whole [`DocumentModel`]. Each one follows the usual
//! contract: validate first, mutate second, and an `Err` leaves the model as it was.
//!
//! Instance data (overrides, variant selection, property values, slot fills) lives in the
//! Instance node itself, so `lamina-system` resolves it on demand and every edit shows up in
//! every instance without a separate update step (Req 43.1).

use std::collections::BTreeSet;

use lamina_scene::kurbo::Affine;
use lamina_scene::{
    find_instance_cycle, override_key, purge_refs, restore_refs, validate_node_property, DocumentModel, Node, NodeId,
    NodeKind, Override, PropKind, PropValue, PurgedRefs, ResolvedNode, SlotFill, Subtree, VariantSel,
};

use crate::model_edit::{InsertNodeChecked, ModelCommand};
use crate::{CommandError, Result};

fn not_applied() -> CommandError {
    CommandError::Invalid("command has not been applied".into())
}

fn invalid(msg: impl Into<String>) -> CommandError {
    CommandError::Invalid(msg.into())
}

/// The component an instance points at, checked to be a Component.
fn component_of(m: &DocumentModel, instance: NodeId) -> Result<NodeId> {
    let n = m.graph.get(instance).ok_or(CommandError::MissingNode(instance))?;
    let NodeKind::Instance { component, .. } = &n.kind else {
        return Err(invalid("node is not an instance"));
    };
    match m.graph.get(*component).map(|c| &c.kind) {
        Some(NodeKind::Component { .. }) => Ok(*component),
        _ => Err(invalid("the instance's component does not exist")),
    }
}

/// Mutable access to the override list of an instance.
fn instance_mut(m: &mut DocumentModel, id: NodeId) -> Result<&mut NodeKind> {
    match m.graph.get_mut(id) {
        Some(n) if matches!(n.kind, NodeKind::Instance { .. }) => Ok(&mut n.kind),
        Some(_) => Err(invalid("node is not an instance")),
        None => Err(CommandError::MissingNode(id)),
    }
}

// ---------------------------------------------------------------------------------------------
// CreateComponent
// ---------------------------------------------------------------------------------------------

/// Turns the selected siblings into the content of a new main Component, placed where the first
/// selected node was.
pub struct CreateComponent {
    pub selection: Vec<NodeId>,
    pub name: String,
    /// `(node, original index, original transform)`, ascending by index.
    moved: Vec<(NodeId, usize, Affine)>,
    parent: Option<NodeId>,
    component: Option<NodeId>,
    /// The childless component removed by `revert`, restored by the next `apply`.
    saved: Option<Subtree>,
}

impl CreateComponent {
    pub fn new(selection: Vec<NodeId>, name: impl Into<String>) -> Self {
        Self { selection, name: name.into(), moved: Vec::new(), parent: None, component: None, saved: None }
    }

    /// The new Component's id after `apply`.
    pub fn component_id(&self) -> Option<NodeId> {
        self.component
    }

    fn undo_moves(m: &mut DocumentModel, parent: NodeId, component: NodeId, moved: &[(NodeId, usize, Affine)]) -> Result<()> {
        // The component sits at the first selected node's index, so every original index below
        // is one higher while it is there.
        for (id, idx, t) in moved {
            m.graph.reparent(*id, parent, idx + 1)?;
            if let Some(n) = m.graph.get_mut(*id) {
                n.transform = *t;
            }
        }
        m.graph.remove(component)?;
        Ok(())
    }
}

impl ModelCommand for CreateComponent {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if let (Some(st), Some(parent)) = (self.saved.take(), self.parent) {
            let comp = st.root_id();
            m.graph.restore(st.clone()).inspect_err(|_| self.saved = Some(st))?;
            let moved = self.moved.clone();
            for (i, (id, ..)) in moved.iter().enumerate() {
                m.graph.reparent(*id, comp, i)?;
            }
            for (id, _, t) in &moved {
                if let Some(n) = m.graph.get_mut(*id) {
                    n.transform = *t;
                }
            }
            self.parent = Some(parent);
            return Ok(());
        }

        let Some(first) = self.selection.first() else { return Err(invalid("nothing is selected")) };
        let parent = m.graph.get(*first).ok_or(CommandError::MissingNode(*first))?.parent.ok_or_else(|| invalid("the root cannot be a component"))?;
        if parent == m.graph.root() {
            return Err(invalid("a component cannot be made from top-level nodes"));
        }
        let unique: BTreeSet<NodeId> = self.selection.iter().copied().collect();
        if unique.len() != self.selection.len() {
            return Err(invalid("selection lists a node twice"));
        }
        let siblings = m.graph.get(parent).map(|p| p.children.clone()).unwrap_or_default();
        let mut moved = Vec::new();
        for id in &self.selection {
            let n = m.graph.get(*id).ok_or(CommandError::MissingNode(*id))?;
            if n.parent != Some(parent) {
                return Err(invalid("selected nodes must share one parent"));
            }
            let idx = siblings.iter().position(|s| s == id).ok_or(CommandError::MissingNode(*id))?;
            moved.push((*id, idx, n.transform));
        }
        moved.sort_by_key(|(_, i, _)| *i);

        let node = Node::new(
            self.name.clone(),
            NodeKind::Component { variants: Default::default(), props: Vec::new(), slots: Vec::new() },
        );
        let comp = m.graph.insert(parent, moved[0].1, node)?;
        let mut done = 0;
        let mut failure = None;
        for (id, _, t) in &moved {
            match m.graph.reparent(*id, comp, done) {
                Ok(()) => {
                    if let Some(n) = m.graph.get_mut(*id) {
                        n.transform = *t;
                    }
                    done += 1;
                }
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failure {
            // Put back what moved and drop the component. The nodes' own placement is already
            // consistent, so a failure here cannot be reported better than the first error.
            let _ = Self::undo_moves(m, parent, comp, &moved[..done]);
            return Err(e.into());
        }
        self.moved = moved;
        self.parent = Some(parent);
        self.component = Some(comp);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (parent, comp) = self.parent.zip(self.component).ok_or_else(not_applied)?;
        let moved = self.moved.clone();
        for (id, idx, t) in &moved {
            m.graph.reparent(*id, parent, idx + 1)?;
            if let Some(n) = m.graph.get_mut(*id) {
                n.transform = *t;
            }
        }
        self.saved = Some(m.graph.remove(comp)?);
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// CreateInstance
// ---------------------------------------------------------------------------------------------

/// Places a new Instance of a Component. Rejects an instance inside its own component.
pub struct CreateInstance {
    pub component: NodeId,
    inner: InsertNodeChecked,
}

impl CreateInstance {
    pub fn new(component: NodeId, parent: NodeId, index: usize, name: impl Into<String>, transform: Affine) -> Self {
        let mut node = Node::new(
            name,
            NodeKind::Instance {
                component,
                variant: VariantSel::default(),
                overrides: Vec::new(),
                prop_values: Vec::new(),
                slots: Vec::new(),
            },
        );
        node.transform = transform;
        Self { component, inner: InsertNodeChecked::new(parent, index, node) }
    }

    pub fn instance_id(&self) -> Option<NodeId> {
        self.inner.inserted_id()
    }
}

impl ModelCommand for CreateInstance {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if !matches!(m.graph.get(self.component).map(|n| &n.kind), Some(NodeKind::Component { .. })) {
            return Err(invalid("target is not a component"));
        }
        self.inner.apply(m)
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        self.inner.revert(m)
    }
}

// ---------------------------------------------------------------------------------------------
// SetVariant
// ---------------------------------------------------------------------------------------------

/// Chooses the variant of an instance, one value per axis.
pub struct SetVariant {
    pub instance: NodeId,
    pub selection: VariantSel,
    old: Option<VariantSel>,
}

impl SetVariant {
    pub fn new(instance: NodeId, selection: VariantSel) -> Self {
        Self { instance, selection, old: None }
    }
}

impl ModelCommand for SetVariant {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let comp = component_of(m, self.instance)?;
        if let Some(NodeKind::Component { variants, .. }) = m.graph.get(comp).map(|c| &c.kind) {
            for (axis, value) in &self.selection.selection {
                let ok = variants.axes.iter().any(|(a, vs)| a == axis && vs.contains(value));
                if !ok {
                    return Err(invalid(format!("`{axis}` = `{value}` is not in the variant matrix")));
                }
            }
        }
        if let NodeKind::Instance { variant, .. } = instance_mut(m, self.instance)? {
            self.old = Some(std::mem::replace(variant, self.selection.clone()));
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        if let NodeKind::Instance { variant, .. } = instance_mut(m, self.instance)? {
            *variant = old;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// SetOverride / ResetOverride
// ---------------------------------------------------------------------------------------------

fn set_override_entry(m: &mut DocumentModel, id: NodeId, key: &str, value: Option<String>) -> Result<Option<String>> {
    let NodeKind::Instance { overrides, .. } = instance_mut(m, id)? else { unreachable!("checked by instance_mut") };
    let pos = overrides.iter().position(|o| o.path == key);
    let old = pos.map(|i| overrides[i].value.clone());
    match (pos, value) {
        (Some(i), Some(v)) => overrides[i].value = v,
        (Some(i), None) => {
            overrides.remove(i);
        }
        (None, Some(v)) => overrides.push(Override { path: key.to_string(), value: v }),
        (None, None) => {}
    }
    Ok(old)
}

/// Overrides one property of one node inside the instance's component.
pub struct SetOverride {
    pub instance: NodeId,
    pub path: String,
    pub property: String,
    pub value: String,
    old: Option<Option<String>>,
}

impl SetOverride {
    pub fn new(instance: NodeId, path: impl Into<String>, property: impl Into<String>, value: impl Into<String>) -> Self {
        Self { instance, path: path.into(), property: property.into(), value: value.into(), old: None }
    }
}

impl ModelCommand for SetOverride {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        component_of(m, self.instance)?;
        validate_node_property(&self.property, &self.value).map_err(invalid)?;
        let key = override_key(&self.path, &self.property);
        self.old = Some(set_override_entry(m, self.instance, &key, Some(self.value.clone()))?);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        set_override_entry(m, self.instance, &override_key(&self.path, &self.property), old)?;
        Ok(())
    }
}

/// Reset Override: removes the entry, so the property follows the main component again
/// (Req 43.3). Resetting a property that is not overridden does nothing.
pub struct ResetOverride {
    pub instance: NodeId,
    pub path: String,
    pub property: String,
    old: Option<Option<String>>,
}

impl ResetOverride {
    pub fn new(instance: NodeId, path: impl Into<String>, property: impl Into<String>) -> Self {
        Self { instance, path: path.into(), property: property.into(), old: None }
    }
}

impl ModelCommand for ResetOverride {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        self.old = Some(set_override_entry(m, self.instance, &override_key(&self.path, &self.property), None)?);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        set_override_entry(m, self.instance, &override_key(&self.path, &self.property), old)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// SetComponentProp
// ---------------------------------------------------------------------------------------------

/// Components reachable from `from` by nested instances (the component itself included).
fn reachable_components(m: &DocumentModel, from: NodeId) -> BTreeSet<NodeId> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![from];
    while let Some(c) = todo.pop() {
        if !seen.insert(c) {
            continue;
        }
        let mut stack = vec![c];
        while let Some(id) = stack.pop() {
            let Some(n) = m.graph.get(id) else { continue };
            if let NodeKind::Instance { component, .. } = &n.kind {
                todo.push(*component);
            }
            stack.extend(n.children.iter().copied());
        }
    }
    seen
}

/// Sets a Boolean, Text or Instance Swap property of an instance.
pub struct SetComponentProp {
    pub instance: NodeId,
    pub name: String,
    pub value: String,
    old: Option<Option<String>>,
}

impl SetComponentProp {
    pub fn new(instance: NodeId, name: impl Into<String>, value: impl Into<String>) -> Self {
        Self { instance, name: name.into(), value: value.into(), old: None }
    }

    fn store(m: &mut DocumentModel, id: NodeId, name: &str, value: Option<String>) -> Result<Option<String>> {
        let NodeKind::Instance { prop_values, .. } = instance_mut(m, id)? else { unreachable!("checked by instance_mut") };
        let pos = prop_values.iter().position(|p| p.name == name);
        let old = pos.map(|i| prop_values[i].value.clone());
        match (pos, value) {
            (Some(i), Some(v)) => prop_values[i].value = v,
            (Some(i), None) => {
                prop_values.remove(i);
            }
            (None, Some(v)) => prop_values.push(PropValue { name: name.to_string(), value: v }),
            (None, None) => {}
        }
        Ok(old)
    }
}

impl ModelCommand for SetComponentProp {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let comp = component_of(m, self.instance)?;
        let Some(NodeKind::Component { props, .. }) = m.graph.get(comp).map(|c| &c.kind) else { unreachable!("checked") };
        let def = props.iter().find(|p| p.name == self.name).ok_or_else(|| invalid(format!("component has no property `{}`", self.name)))?;
        match def.kind {
            PropKind::Boolean if self.value != "true" && self.value != "false" => {
                return Err(invalid("a Boolean property takes `true` or `false`"));
            }
            PropKind::InstanceSwap => {
                let target = self.value.parse::<u64>().map(NodeId).map_err(|_| invalid("an Instance Swap value is a component id"))?;
                if !matches!(m.graph.get(target).map(|n| &n.kind), Some(NodeKind::Component { .. })) {
                    return Err(invalid("swap target is not a component"));
                }
                // The swapped component may not lead back to a component that holds this instance.
                let mut cur = m.graph.get(self.instance).and_then(|n| n.parent);
                let reach = reachable_components(m, target);
                while let Some(p) = cur {
                    if reach.contains(&p) {
                        return Err(invalid("swap would create a reference cycle"));
                    }
                    cur = m.graph.get(p).and_then(|n| n.parent);
                }
            }
            _ => {}
        }
        self.old = Some(Self::store(m, self.instance, &self.name, Some(self.value.clone()))?);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        Self::store(m, self.instance, &self.name, old)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// FillSlot
// ---------------------------------------------------------------------------------------------

/// Adds content to a named slot. The content becomes a child of the instance and a `SlotFill`
/// entry names the slot, so the instance stays attached to its component (Req 43.6).
pub struct FillSlot {
    pub instance: NodeId,
    pub slot: String,
    inner: InsertNodeChecked,
}

impl FillSlot {
    pub fn new(instance: NodeId, slot: impl Into<String>, content: Node) -> Self {
        // The index is fixed up in `apply`, once the child count is known.
        Self { instance, slot: slot.into(), inner: InsertNodeChecked::new(instance, usize::MAX, content) }
    }

    /// The id of the inserted content after `apply`.
    pub fn content_id(&self) -> Option<NodeId> {
        self.inner.inserted_id()
    }
}

impl ModelCommand for FillSlot {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let comp = component_of(m, self.instance)?;
        let Some(NodeKind::Component { slots, .. }) = m.graph.get(comp).map(|c| &c.kind) else { unreachable!("checked") };
        if !slots.iter().any(|s| s.name == self.slot) {
            return Err(invalid(format!("component has no slot `{}`", self.slot)));
        }
        self.inner.index = m.graph.get(self.instance).map_or(0, |n| n.children.len());
        self.inner.apply(m)?;
        let id = self.inner.inserted_id().ok_or_else(not_applied)?;
        if let NodeKind::Instance { slots, .. } = instance_mut(m, self.instance)? {
            slots.push(SlotFill { slot: self.slot.clone(), content: Some(id) });
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.inner.inserted_id().ok_or_else(not_applied)?;
        self.inner.revert(m)?;
        if let NodeKind::Instance { slots, .. } = instance_mut(m, self.instance)? {
            slots.retain(|f| f.content != Some(id));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// DetachInstance
// ---------------------------------------------------------------------------------------------

/// Replaces an instance by plain nodes: a Group holding the resolved tree. The caller resolves
/// the instance (with `lamina_system::resolve_instance`) and passes the result, so detaching
/// keeps what the instance showed, overrides and slot fills included. Nested instances are
/// detached too.
pub struct DetachInstance {
    pub instance: NodeId,
    resolved: ResolvedNode,
    group: Option<NodeId>,
    removed: Option<(Subtree, PurgedRefs)>,
    saved_group: Option<Subtree>,
}

impl DetachInstance {
    pub fn new(instance: NodeId, resolved: ResolvedNode) -> Self {
        Self { instance, resolved, group: None, removed: None, saved_group: None }
    }

    /// The Group that replaced the instance, after `apply`.
    pub fn group_id(&self) -> Option<NodeId> {
        self.group
    }
}

fn insert_resolved(m: &mut DocumentModel, parent: NodeId, index: usize, r: &ResolvedNode) -> Result<NodeId> {
    let mut node = r.node.clone();
    node.parent = None;
    node.children.clear();
    let id = m.graph.insert(parent, index, node)?;
    for (i, c) in r.children.iter().enumerate() {
        insert_resolved(m, id, i, c)?;
    }
    Ok(id)
}

impl ModelCommand for DetachInstance {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let n = m.graph.get(self.instance).ok_or(CommandError::MissingNode(self.instance))?;
        if !matches!(n.kind, NodeKind::Instance { .. }) {
            return Err(invalid("node is not an instance"));
        }
        let parent = n.parent.ok_or_else(|| invalid("the root cannot be detached"))?;
        let index = m.graph.get(parent).and_then(|p| p.children.iter().position(|c| *c == self.instance)).ok_or(CommandError::MissingNode(self.instance))?;

        // Build the replacement beside the instance first, so a failure leaves the model alone.
        let group = match self.saved_group.take() {
            Some(st) => {
                let id = st.root_id();
                m.graph.restore(st.clone()).inspect_err(|_| self.saved_group = Some(st))?;
                id
            }
            None => match insert_resolved(m, parent, index + 1, &self.resolved) {
                Ok(id) => id,
                Err(e) => {
                    // Whatever part of the group was inserted sits right after the instance.
                    let stray = m.graph.get(parent).and_then(|p| p.children.get(index + 1).copied());
                    if let Some(s) = stray {
                        let _ = m.graph.remove(s);
                    }
                    return Err(e);
                }
            },
        };
        let subtree = m.graph.remove(self.instance)?;
        let removed: BTreeSet<NodeId> = subtree.nodes.iter().map(|n| n.id).collect();
        let purged = purge_refs(m, &removed);
        self.removed = Some((subtree, purged));
        self.group = Some(group);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let group = self.group.ok_or_else(not_applied)?;
        let (subtree, purged) = self.removed.take().ok_or_else(not_applied)?;
        let group_tree = m.graph.remove(group)?;
        match m.graph.restore(subtree.clone()) {
            Ok(()) => {
                restore_refs(m, purged);
                self.saved_group = Some(group_tree);
                Ok(())
            }
            Err(e) => {
                let _ = m.graph.restore(group_tree);
                self.removed = Some((subtree, purged));
                Err(e.into())
            }
        }
    }
}

/// Whether the model has a reference cycle among components and instances.
pub fn has_instance_cycle(m: &DocumentModel) -> bool {
    find_instance_cycle(m).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{PropDef, SlotDef, VariantDef};

    fn frame(name: &str) -> Node {
        Node::new(name, NodeKind::Frame { size: Size::new(100.0, 40.0), clip: false, constraints: None, layout: None })
    }

    /// Artboard with two frames "Label" and "Icon", turned into a component "Button".
    fn setup() -> (DocumentModel, NodeId, NodeId, NodeId) {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        let a = m.graph.insert(ab, 0, frame("Label")).unwrap();
        let b = m.graph.insert(ab, 1, frame("Icon")).unwrap();
        let mut c = CreateComponent::new(vec![a, b], "Button");
        c.apply(&mut m).unwrap();
        (m, ab, c.component_id().unwrap(), a)
    }

    #[test]
    fn create_component_moves_selection_and_undo_restores_order_and_transforms() {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        let ids: Vec<NodeId> = (0..4).map(|i| m.graph.insert(ab, i, frame(&format!("n{i}"))).unwrap()).collect();
        m.graph.get_mut(ids[2]).unwrap().transform = Affine::translate((3.0, 4.0));
        let before = m.graph.clone();

        let mut c = CreateComponent::new(vec![ids[2], ids[1]], "C");
        c.apply(&mut m).unwrap();
        let comp = c.component_id().unwrap();
        assert_eq!(m.graph.get(ab).unwrap().children, vec![ids[0], comp, ids[3]]);
        assert_eq!(m.graph.get(comp).unwrap().children, vec![ids[1], ids[2]]);
        assert_eq!(m.graph.world_transform(ids[2]), Affine::translate((3.0, 4.0)));

        c.revert(&mut m).unwrap();
        assert_eq!(m.graph.get(ab).unwrap().children, before.get(ab).unwrap().children);
        assert_eq!(m.graph.get(ids[2]).unwrap().transform, Affine::translate((3.0, 4.0)));
        c.apply(&mut m).unwrap();
        assert_eq!(m.graph.get(comp).unwrap().children, vec![ids[1], ids[2]]);
        assert!(m.graph.validate().is_ok());
    }

    #[test]
    fn create_component_rejects_mixed_parents() {
        let (mut m, ab, comp, a) = setup();
        let other = m.graph.insert(ab, 1, frame("Other")).unwrap();
        let mut c = CreateComponent::new(vec![other, a], "X");
        assert!(c.apply(&mut m).is_err());
        assert_eq!(m.graph.get(ab).unwrap().children, vec![comp, other]);
    }

    #[test]
    fn instance_inside_its_own_component_is_rejected() {
        let (mut m, ab, comp, _) = setup();
        let mut ok = CreateInstance::new(comp, ab, 1, "Button", Affine::IDENTITY);
        ok.apply(&mut m).unwrap();
        let before = m.graph.clone();
        let mut bad = CreateInstance::new(comp, comp, 0, "Button", Affine::IDENTITY);
        assert!(bad.apply(&mut m).is_err());
        // The id counter is monotonic and not rolled back; the nodes are what must match.
        assert!(m.graph.iter().eq(before.iter()));
        ok.revert(&mut m).unwrap();
        assert!(!has_instance_cycle(&m));
    }

    #[test]
    fn set_variant_override_and_reset_round_trip() {
        let (mut m, ab, comp, _) = setup();
        if let NodeKind::Component { variants, .. } = &mut m.graph.get_mut(comp).unwrap().kind {
            variants.axes = vec![("State".into(), vec!["Rest".into(), "Hover".into()])];
            variants.variants = vec![VariantDef { selection: vec![], root: NodeId(9999) }];
        }
        let mut ci = CreateInstance::new(comp, ab, 1, "Button", Affine::IDENTITY);
        ci.apply(&mut m).unwrap();
        let inst = ci.instance_id().unwrap();

        let mut bad = SetVariant::new(inst, VariantSel { selection: vec![("State".into(), "Nope".into())] });
        assert!(bad.apply(&mut m).is_err());
        let mut sv = SetVariant::new(inst, VariantSel { selection: vec![("State".into(), "Hover".into())] });
        sv.apply(&mut m).unwrap();

        assert!(SetOverride::new(inst, "Label", "opacity", "7").apply(&mut m).is_err());
        let mut so = SetOverride::new(inst, "Label", "opacity", "0.5");
        so.apply(&mut m).unwrap();
        let mut so2 = SetOverride::new(inst, "Label", "opacity", "0.25");
        so2.apply(&mut m).unwrap();
        let count = |m: &DocumentModel| match &m.graph.get(inst).unwrap().kind {
            NodeKind::Instance { overrides, .. } => overrides.len(),
            _ => unreachable!(),
        };
        assert_eq!(count(&m), 1);

        let mut reset = ResetOverride::new(inst, "Label", "opacity");
        reset.apply(&mut m).unwrap();
        assert_eq!(count(&m), 0);
        reset.revert(&mut m).unwrap();
        assert_eq!(count(&m), 1);
        so2.revert(&mut m).unwrap();
        match &m.graph.get(inst).unwrap().kind {
            NodeKind::Instance { overrides, .. } => assert_eq!(overrides[0].value, "0.5"),
            _ => unreachable!(),
        }
    }

    #[test]
    fn component_props_validate_by_kind() {
        let (mut m, ab, comp, _) = setup();
        if let NodeKind::Component { props, .. } = &mut m.graph.get_mut(comp).unwrap().kind {
            props.push(PropDef { name: "Show icon".into(), default: "true".into(), kind: PropKind::Boolean, target: "Icon".into() });
            props.push(PropDef { name: "Swap".into(), default: "0".into(), kind: PropKind::InstanceSwap, target: "Icon".into() });
        }
        let mut ci = CreateInstance::new(comp, ab, 1, "Button", Affine::IDENTITY);
        ci.apply(&mut m).unwrap();
        let inst = ci.instance_id().unwrap();
        assert!(SetComponentProp::new(inst, "Show icon", "maybe").apply(&mut m).is_err());
        assert!(SetComponentProp::new(inst, "Missing", "true").apply(&mut m).is_err());
        let mut ok = SetComponentProp::new(inst, "Show icon", "false");
        ok.apply(&mut m).unwrap();
        // Swapping an instance to its own component, from outside it, is fine.
        assert!(SetComponentProp::new(inst, "Swap", comp.0.to_string()).apply(&mut m).is_ok());
        ok.revert(&mut m).unwrap();
    }

    #[test]
    fn fill_slot_keeps_the_instance_attached_and_undoes() {
        let (mut m, ab, comp, _) = setup();
        if let NodeKind::Component { slots, .. } = &mut m.graph.get_mut(comp).unwrap().kind {
            slots.push(SlotDef { name: "Content".into() });
        }
        let mut ci = CreateInstance::new(comp, ab, 1, "Button", Affine::IDENTITY);
        ci.apply(&mut m).unwrap();
        let inst = ci.instance_id().unwrap();
        assert!(FillSlot::new(inst, "Nope", frame("x")).apply(&mut m).is_err());
        let mut fs = FillSlot::new(inst, "Content", frame("Body"));
        fs.apply(&mut m).unwrap();
        let body = fs.content_id().unwrap();
        assert_eq!(m.graph.get(inst).unwrap().children, vec![body]);
        match &m.graph.get(inst).unwrap().kind {
            NodeKind::Instance { slots, component, .. } => {
                assert_eq!(slots, &vec![SlotFill { slot: "Content".into(), content: Some(body) }]);
                assert_eq!(*component, comp);
            }
            _ => unreachable!(),
        }
        fs.revert(&mut m).unwrap();
        assert!(m.graph.get(inst).unwrap().children.is_empty());
        fs.apply(&mut m).unwrap();
        assert_eq!(fs.content_id(), Some(body));
    }

    #[test]
    fn detach_replaces_instance_with_a_group_and_undoes() {
        let (mut m, ab, comp, _) = setup();
        let mut ci = CreateInstance::new(comp, ab, 1, "Button", Affine::IDENTITY);
        ci.apply(&mut m).unwrap();
        let inst = ci.instance_id().unwrap();
        let mut root = Node::group("Button");
        root.transform = Affine::translate((5.0, 5.0));
        let leaf = ResolvedNode { path: "Label".into(), node: frame("Label"), children: vec![] };
        let resolved = ResolvedNode { path: String::new(), node: root, children: vec![leaf] };
        let before = m.graph.clone();

        let mut d = DetachInstance::new(inst, resolved);
        d.apply(&mut m).unwrap();
        let g = d.group_id().unwrap();
        assert!(m.graph.get(inst).is_none());
        assert_eq!(m.graph.get(ab).unwrap().children, vec![comp, g]);
        assert_eq!(m.graph.get(g).unwrap().children.len(), 1);
        assert!(m.graph.validate().is_ok());

        d.revert(&mut m).unwrap();
        assert_eq!(m.graph.get(ab).unwrap().children, before.get(ab).unwrap().children);
        assert!(m.graph.get(inst).is_some() && m.graph.get(g).is_none());
        d.apply(&mut m).unwrap();
        assert_eq!(d.group_id(), Some(g));
    }
}
