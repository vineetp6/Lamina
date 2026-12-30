//! Document-level edits that touch entity tables as well as the scene graph (Req 6.4, 6.5, 44.6,
//! 46.5): deleting a node purges references to it, and reparent, instance, symbol and token
//! alias edits are rejected when they would create a reference cycle.
//!
//! These commands work on a [`DocumentModel`] rather than a bare `SceneGraph`, so they use
//! [`ModelCommand`]. It has the same transactional contract as [`crate::Command`]: an `Err`
//! leaves the model exactly as it was.

use std::collections::{BTreeMap, BTreeSet};

use lamina_scene::kurbo::Affine;
use lamina_scene::{
    alias_would_cycle, find_instance_cycle, purge_refs_with_worlds, restore_refs, DocumentModel, Node, NodeId, NodeKind,
    PurgedRefs, SymbolId, Subtree, TokenId, TokenValue,
};

use crate::{CommandError, Result};

fn cycle_err(what: &str) -> CommandError {
    CommandError::Invalid(format!("{what} would create a reference cycle"))
}

/// An undoable edit of a whole [`DocumentModel`].
pub trait ModelCommand: Send {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()>;
    fn revert(&mut self, m: &mut DocumentModel) -> Result<()>;
}

/// Deletes a node and its subtree and runs `PurgeRefs` in the same command. Undo restores the
/// subtree and every purged reference.
pub struct DeleteNodeWithPurge {
    pub id: NodeId,
    saved: Option<(Subtree, PurgedRefs)>,
}

impl DeleteNodeWithPurge {
    pub fn new(id: NodeId) -> Self {
        Self { id, saved: None }
    }

    /// Instances left pointing at the deleted component after the last `apply`.
    pub fn dangling_instances(&self) -> &[NodeId] {
        self.saved.as_ref().map_or(&[], |(_, p)| &p.dangling_instances)
    }
}

impl ModelCommand for DeleteNodeWithPurge {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        // Comment pins keep where their node was, so take its world transforms before removal.
        let mut worlds = BTreeMap::new();
        let mut stack = vec![self.id];
        while let Some(id) = stack.pop() {
            if let Some(n) = m.graph.get(id) {
                worlds.insert(id, m.graph.world_transform(id));
                stack.extend(n.children.iter().copied());
            }
        }
        let subtree = m.graph.remove(self.id)?;
        let removed: BTreeSet<NodeId> = subtree.nodes.iter().map(|n| n.id).collect();
        let purged = purge_refs_with_worlds(m, &removed, &worlds);
        self.saved = Some((subtree, purged));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (subtree, purged) = self.saved.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        match m.graph.restore(subtree.clone()) {
            Ok(()) => {
                restore_refs(m, purged);
                Ok(())
            }
            Err(e) => {
                self.saved = Some((subtree, purged));
                Err(e.into())
            }
        }
    }
}

/// Moves a node, rejecting moves that make a node its own descendant or close an instance cycle
/// (for example moving an instance of `A` into `A`).
pub struct ReparentChecked {
    pub id: NodeId,
    pub new_parent: NodeId,
    pub index: usize,
    old: Option<(NodeId, usize, Affine)>,
}

impl ReparentChecked {
    pub fn new(id: NodeId, new_parent: NodeId, index: usize) -> Self {
        Self { id, new_parent, index, old: None }
    }
}

fn position(m: &DocumentModel, id: NodeId) -> Result<(NodeId, usize, Affine)> {
    let n = m.graph.get(id).ok_or(CommandError::MissingNode(id))?;
    let parent = n.parent.ok_or_else(|| CommandError::Invalid("the root cannot be moved".into()))?;
    let idx = m
        .graph
        .get(parent)
        .and_then(|p| p.children.iter().position(|c| *c == id))
        .ok_or(CommandError::MissingNode(id))?;
    Ok((parent, idx, n.transform))
}

fn put_back(m: &mut DocumentModel, id: NodeId, old: (NodeId, usize, Affine)) -> Result<()> {
    m.graph.reparent(id, old.0, old.1)?;
    if let Some(n) = m.graph.get_mut(id) {
        n.transform = old.2;
    }
    Ok(())
}

impl ModelCommand for ReparentChecked {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = position(m, self.id)?;
        m.graph.reparent(self.id, self.new_parent, self.index)?;
        if find_instance_cycle(m).is_some() {
            put_back(m, self.id, old)?;
            return Err(cycle_err("reparent"));
        }
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        put_back(m, self.id, old)
    }
}

/// Inserts a node, rejecting an instance or symbol instance that closes a cycle.
pub struct InsertNodeChecked {
    pub parent: NodeId,
    pub index: usize,
    node: Option<Node>,
    saved: Option<Subtree>,
    inserted: Option<NodeId>,
}

impl InsertNodeChecked {
    pub fn new(parent: NodeId, index: usize, node: Node) -> Self {
        Self { parent, index, node: Some(node), saved: None, inserted: None }
    }

    pub fn inserted_id(&self) -> Option<NodeId> {
        self.inserted
    }
}

impl ModelCommand for InsertNodeChecked {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if let Some(st) = self.saved.take() {
            return m.graph.restore(st.clone()).map_err(|e| {
                self.saved = Some(st);
                e.into()
            });
        }
        let node = self.node.clone().ok_or_else(|| CommandError::Invalid("command has no node".into()))?;
        let id = m.graph.insert(self.parent, self.index, node)?;
        if find_instance_cycle(m).is_some() {
            m.graph.remove(id)?;
            return Err(cycle_err("insert"));
        }
        self.inserted = Some(id);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.inserted.ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        self.saved = Some(m.graph.remove(id)?);
        Ok(())
    }
}

/// Points an instance at a different component, rejecting cycles.
pub struct SetInstanceComponent {
    pub id: NodeId,
    pub component: NodeId,
    old: Option<NodeId>,
}

impl SetInstanceComponent {
    pub fn new(id: NodeId, component: NodeId) -> Self {
        Self { id, component, old: None }
    }
}

fn instance_component(m: &mut DocumentModel, id: NodeId) -> Result<&mut NodeId> {
    match &mut m.graph.get_mut(id).ok_or(CommandError::MissingNode(id))?.kind {
        NodeKind::Instance { component, .. } => Ok(component),
        _ => Err(CommandError::Invalid("node is not an instance".into())),
    }
}

impl ModelCommand for SetInstanceComponent {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if !matches!(m.graph.get(self.component).map(|n| &n.kind), Some(NodeKind::Component { .. })) {
            return Err(CommandError::Invalid("target is not a component".into()));
        }
        let slot = instance_component(m, self.id)?;
        let old = std::mem::replace(slot, self.component);
        if find_instance_cycle(m).is_some() {
            *instance_component(m, self.id)? = old;
            return Err(cycle_err("instance edit"));
        }
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        *instance_component(m, self.id)? = old;
        Ok(())
    }
}

/// Sets the root node of a symbol definition, rejecting cycles.
pub struct SetSymbolRoot {
    pub symbol: SymbolId,
    pub root: Option<NodeId>,
    old: Option<Option<NodeId>>,
}

impl SetSymbolRoot {
    pub fn new(symbol: SymbolId, root: Option<NodeId>) -> Self {
        Self { symbol, root, old: None }
    }
}

fn symbol_root(m: &mut DocumentModel, id: SymbolId) -> Result<&mut Option<NodeId>> {
    m.symbols
        .iter_mut()
        .find(|s| s.id == id)
        .map(|s| &mut s.root)
        .ok_or_else(|| CommandError::Invalid("symbol does not exist".into()))
}

impl ModelCommand for SetSymbolRoot {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if let Some(r) = self.root {
            if m.graph.get(r).is_none() {
                return Err(CommandError::MissingNode(r));
            }
        }
        let old = std::mem::replace(symbol_root(m, self.symbol)?, self.root);
        if find_instance_cycle(m).is_some() {
            *symbol_root(m, self.symbol)? = old;
            return Err(cycle_err("symbol edit"));
        }
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        *symbol_root(m, self.symbol)? = old;
        Ok(())
    }
}

/// Makes one mode value of a token an alias of another token, rejecting alias cycles.
pub struct SetTokenAlias {
    pub token: TokenId,
    pub mode: lamina_scene::ModeId,
    pub target: TokenId,
    old: Option<TokenValue>,
}

impl SetTokenAlias {
    pub fn new(token: TokenId, mode: lamina_scene::ModeId, target: TokenId) -> Self {
        Self { token, mode, target, old: None }
    }
}

fn token_value(m: &mut DocumentModel, token: TokenId, mode: lamina_scene::ModeId) -> Result<&mut TokenValue> {
    m.token_collections
        .iter_mut()
        .flat_map(|c| c.tokens.iter_mut())
        .find(|t| t.id == token)
        .and_then(|t| t.values.iter_mut().find(|(md, _)| *md == mode).map(|(_, v)| v))
        .ok_or_else(|| CommandError::Invalid("token or mode value does not exist".into()))
}

impl ModelCommand for SetTokenAlias {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        token_value(m, self.token, self.mode)?;
        let target_exists = m.token_collections.iter().flat_map(|c| c.tokens.iter()).any(|t| t.id == self.target);
        if !target_exists {
            return Err(CommandError::Invalid("alias target does not exist".into()));
        }
        if alias_would_cycle(m, self.token, self.target) {
            return Err(cycle_err("alias"));
        }
        let slot = token_value(m, self.token, self.mode)?;
        self.old = Some(std::mem::replace(slot, TokenValue::Alias(self.target)));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(|| CommandError::Invalid("command has not been applied".into()))?;
        *token_value(m, self.token, self.mode)? = old;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Action, ModeId, Token, Trigger, VariantSel};

    fn component() -> Node {
        Node::new("c", NodeKind::Component { variants: Default::default(), props: vec![], slots: vec![] })
    }

    fn instance(of: NodeId) -> Node {
        Node::new("i", NodeKind::Instance {
            component: of,
            variant: VariantSel::default(),
            overrides: vec![],
            prop_values: vec![],
            slots: vec![],
        })
    }

    fn model() -> (DocumentModel, NodeId, NodeId, NodeId) {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(50.0, 50.0))).unwrap();
        let a = m.graph.insert(ab, 0, component()).unwrap();
        let b = m.graph.insert(ab, 1, component()).unwrap();
        (m, ab, a, b)
    }

    #[test]
    fn delete_purges_refs_and_undo_restores_them() {
        let (mut m, ab, a, b) = model();
        m.add_interaction(b, Trigger::Click, Action::NavigateTo(a));
        m.add_interaction(ab, Trigger::Click, Action::Back);
        let before = m.clone();
        let mut cmd = DeleteNodeWithPurge::new(a);
        cmd.apply(&mut m).unwrap();
        assert!(m.graph.get(a).is_none());
        assert_eq!(m.interactions.len(), 1);
        cmd.revert(&mut m).unwrap();
        assert_eq!(m, before);
        cmd.apply(&mut m).unwrap();
        assert_eq!(m.interactions.len(), 1);
    }

    #[test]
    fn reparent_into_instance_cycle_is_rejected_and_model_unchanged() {
        let (mut m, ab, a, b) = model();
        let ia = m.graph.insert(ab, 2, instance(a)).unwrap();
        let before = m.clone();
        // Moving the instance of `a` into `a` makes `a` instance itself.
        let mut cmd = ReparentChecked::new(ia, a, 0);
        assert!(cmd.apply(&mut m).is_err());
        assert_eq!(m, before);
        // Moving it into `b` is fine and undoable.
        let mut ok = ReparentChecked::new(ia, b, 0);
        ok.apply(&mut m).unwrap();
        ok.revert(&mut m).unwrap();
        assert_eq!(m, before);
    }

    #[test]
    fn instance_symbol_and_alias_edits_reject_cycles() {
        let (mut m, ab, a, b) = model();
        m.graph.insert(a, 0, instance(b)).unwrap();
        let ib = m.graph.insert(ab, 2, instance(a)).unwrap();
        let before = m.clone();
        // Insert an instance of `a` into `b` closes a -> b -> a.
        let mut ins = InsertNodeChecked::new(b, 0, instance(a));
        assert!(ins.apply(&mut m).is_err());
        // The graph's monotonic id counter may advance; contents must not change.
        let nodes = |m: &DocumentModel| m.graph.iter().cloned().collect::<Vec<_>>();
        assert_eq!(nodes(&m).len(), nodes(&before).len());
        assert!(nodes(&before).iter().all(|n| m.graph.get(n.id) == Some(n)));
        let before = m.clone();
        // Retarget the instance inside `a` (b) is untouched; retarget `ib` to `b` is fine.
        let mut set = SetInstanceComponent::new(ib, b);
        set.apply(&mut m).unwrap();
        set.revert(&mut m).unwrap();
        assert_eq!(m, before);

        // Symbol root cycle.
        let g = m.graph.insert(ab, 3, Node::group("g")).unwrap();
        let sym = m.add_symbol("S", None);
        m.graph
            .insert(g, 0, Node::new("si", NodeKind::SymbolInstance { symbol: sym, tint: None, overrides: vec![] }))
            .unwrap();
        let before = m.clone();
        let mut root = SetSymbolRoot::new(sym, Some(g));
        assert!(root.apply(&mut m).is_err());
        assert_eq!(m, before);

        // Token alias cycle.
        let c = m.add_token_collection("c");
        let mode = ModeId(900);
        let col = m.token_collections.iter_mut().find(|x| x.id == c).unwrap();
        col.tokens.push(Token::new(TokenId(901), "x", vec![(mode, TokenValue::Number(1.0))]));
        col.tokens.push(Token::new(TokenId(902), "y", vec![(mode, TokenValue::Alias(TokenId(901)))]));
        let before = m.clone();
        let mut al = SetTokenAlias::new(TokenId(901), mode, TokenId(902));
        assert!(al.apply(&mut m).is_err());
        assert_eq!(m, before);
        let mut ok = SetTokenAlias::new(TokenId(902), mode, TokenId(901));
        ok.apply(&mut m).unwrap();
        ok.revert(&mut m).unwrap();
    }
}
