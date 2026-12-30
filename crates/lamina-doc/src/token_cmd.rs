//! Design-token commands (Req 44): collections, modes, token values, bindings and mode
//! overrides. All of them are [`ModelCommand`]s: an `Err` leaves the model unchanged.
//!
//! Setting a value does not reject aliases that are missing or cyclic. Resolution reports
//! those and the renderer keeps the previous value (Req 44.6).

use lamina_scene::{
    DocumentModel, ModeId, ModeRef, NodeId, Token, TokenBinding, TokenCollection, TokenCollectionId, TokenId,
    TokenValue,
};

use crate::model_edit::ModelCommand;
use crate::{CommandError, Result};

fn invalid(msg: &str) -> CommandError {
    CommandError::Invalid(msg.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

fn collection_mut(m: &mut DocumentModel, id: TokenCollectionId) -> Result<&mut TokenCollection> {
    m.token_collections.iter_mut().find(|c| c.id == id).ok_or_else(|| invalid("token collection does not exist"))
}

/// Creates a collection with one mode named `Default`.
pub struct CreateCollection {
    pub name: String,
    created: Option<(TokenCollectionId, ModeId)>,
}

impl CreateCollection {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), created: None }
    }

    /// The id of the created collection after `apply`.
    pub fn collection(&self) -> Option<TokenCollectionId> {
        self.created.map(|(c, _)| c)
    }
}

impl ModelCommand for CreateCollection {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        // Redo reuses the ids so later commands that refer to them stay valid.
        let (id, mode) = match self.created {
            Some(ids) => ids,
            None => (TokenCollectionId(m.alloc_entity_id()), ModeId(m.alloc_entity_id())),
        };
        self.created = Some((id, mode));
        m.token_collections.push(TokenCollection {
            id,
            name: self.name.clone(),
            modes: vec![(mode, "Default".into())],
            tokens: Vec::new(),
            groups: Vec::new(),
        });
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (id, _) = self.created.ok_or_else(not_applied)?;
        m.token_collections.retain(|c| c.id != id);
        Ok(())
    }
}

/// Adds a mode. Each token gets the value of the collection's default mode for it.
pub struct AddMode {
    pub collection: TokenCollectionId,
    pub name: String,
    mode: Option<ModeId>,
}

impl AddMode {
    pub fn new(collection: TokenCollectionId, name: impl Into<String>) -> Self {
        Self { collection, name: name.into(), mode: None }
    }

    pub fn mode(&self) -> Option<ModeId> {
        self.mode
    }
}

impl ModelCommand for AddMode {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let mode = match self.mode {
            Some(id) => id,
            None => {
                collection_mut(m, self.collection)?;
                ModeId(m.alloc_entity_id())
            }
        };
        let c = collection_mut(m, self.collection)?;
        if c.modes.iter().any(|(_, n)| *n == self.name) {
            return Err(invalid("a mode with this name already exists"));
        }
        let default = c.modes.first().map(|(d, _)| *d);
        for t in &mut c.tokens {
            let v = t.values.iter().find(|(d, _)| Some(*d) == default).or_else(|| t.values.first()).map(|(_, v)| v.clone());
            if let Some(v) = v {
                t.values.push((mode, v));
            }
        }
        c.modes.push((mode, self.name.clone()));
        self.mode = Some(mode);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let mode = self.mode.ok_or_else(not_applied)?;
        let c = collection_mut(m, self.collection)?;
        c.modes.retain(|(id, _)| *id != mode);
        for t in &mut c.tokens {
            t.values.retain(|(id, _)| *id != mode);
        }
        Ok(())
    }
}

/// Which token a [`SetTokenValue`] writes.
#[derive(Clone, Debug, PartialEq)]
pub enum TokenTarget {
    Existing(TokenId),
    /// A new token with this dotted path. Every mode starts with the value.
    New(String),
}

/// Sets the value of a token in one mode, or creates the token.
pub struct SetTokenValue {
    pub collection: TokenCollectionId,
    pub target: TokenTarget,
    pub mode: ModeId,
    pub value: TokenValue,
    undo: Option<SetUndo>,
}

enum SetUndo {
    Old(TokenId, Option<TokenValue>),
    Created(TokenId),
}

impl SetTokenValue {
    pub fn new(collection: TokenCollectionId, token: TokenId, mode: ModeId, value: TokenValue) -> Self {
        Self { collection, target: TokenTarget::Existing(token), mode, value, undo: None }
    }

    pub fn create(collection: TokenCollectionId, path: impl Into<String>, mode: ModeId, value: TokenValue) -> Self {
        Self { collection, target: TokenTarget::New(path.into()), mode, value, undo: None }
    }

    /// The id of the written token after `apply`.
    pub fn token(&self) -> Option<TokenId> {
        match self.undo.as_ref()? {
            SetUndo::Old(id, _) | SetUndo::Created(id) => Some(*id),
        }
    }
}

impl ModelCommand for SetTokenValue {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        {
            let c = collection_mut(m, self.collection)?;
            if !c.modes.iter().any(|(id, _)| *id == self.mode) {
                return Err(invalid("mode does not exist"));
            }
            match &self.target {
                TokenTarget::Existing(id) => {
                    if !c.tokens.iter().any(|t| t.id == *id) {
                        return Err(invalid("token does not exist"));
                    }
                }
                TokenTarget::New(path) => {
                    if path.is_empty() || path.split('.').any(str::is_empty) {
                        return Err(invalid("token path must be dotted non-empty segments"));
                    }
                    if c.tokens.iter().any(|t| t.name == *path) {
                        return Err(invalid("a token with this path already exists"));
                    }
                }
            }
        }
        match self.target.clone() {
            TokenTarget::Existing(id) => {
                let c = collection_mut(m, self.collection)?;
                let t = c.tokens.iter_mut().find(|t| t.id == id).ok_or_else(|| invalid("token does not exist"))?;
                let old = match t.values.iter_mut().find(|(md, _)| *md == self.mode) {
                    Some((_, slot)) => Some(std::mem::replace(slot, self.value.clone())),
                    None => {
                        t.values.push((self.mode, self.value.clone()));
                        None
                    }
                };
                self.undo = Some(SetUndo::Old(id, old));
            }
            TokenTarget::New(path) => {
                let id = match &self.undo {
                    Some(SetUndo::Created(id)) => *id,
                    _ => TokenId(m.alloc_entity_id()),
                };
                let c = collection_mut(m, self.collection)?;
                let values = c.modes.iter().map(|(md, _)| (*md, self.value.clone())).collect();
                c.tokens.push(Token::new(id, path, values));
                self.undo = Some(SetUndo::Created(id));
            }
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let mode = self.mode;
        match self.undo.take().ok_or_else(not_applied)? {
            SetUndo::Created(id) => {
                collection_mut(m, self.collection)?.tokens.retain(|t| t.id != id);
                self.undo = Some(SetUndo::Created(id));
            }
            SetUndo::Old(id, old) => {
                let t = collection_mut(m, self.collection)?
                    .tokens
                    .iter_mut()
                    .find(|t| t.id == id)
                    .ok_or_else(|| invalid("token does not exist"))?;
                match old {
                    Some(v) => {
                        if let Some((_, slot)) = t.values.iter_mut().find(|(md, _)| *md == mode) {
                            *slot = v;
                        }
                    }
                    None => t.values.retain(|(md, _)| *md != mode),
                }
            }
        }
        Ok(())
    }
}

/// Binds a node property path to a token, replacing an earlier binding of the same property.
pub struct BindProperty {
    pub node: NodeId,
    pub property: String,
    pub token: TokenId,
    old: Option<Vec<TokenBinding>>,
}

impl BindProperty {
    pub fn new(node: NodeId, property: impl Into<String>, token: TokenId) -> Self {
        Self { node, property: property.into(), token, old: None }
    }
}

impl ModelCommand for BindProperty {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if !m.token_collections.iter().any(|c| c.tokens.iter().any(|t| t.id == self.token)) {
            return Err(invalid("token does not exist"));
        }
        if self.property.is_empty() {
            return Err(invalid("property path is empty"));
        }
        let n = m.graph.get_mut(self.node).ok_or_else(|| invalid("node does not exist"))?;
        self.old = Some(n.bindings.clone());
        n.bindings.retain(|b| b.property != self.property);
        n.bindings.push(TokenBinding { property: self.property.clone(), token: self.token });
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        m.graph.get_mut(self.node).ok_or_else(|| invalid("node does not exist"))?.bindings = old;
        Ok(())
    }
}

/// Removes the binding of a property. The node keeps the last applied value only as derived
/// data, so after unbinding it draws with its own stored value.
pub struct UnbindProperty {
    pub node: NodeId,
    pub property: String,
    old: Option<Vec<TokenBinding>>,
}

impl UnbindProperty {
    pub fn new(node: NodeId, property: impl Into<String>) -> Self {
        Self { node, property: property.into(), old: None }
    }
}

impl ModelCommand for UnbindProperty {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let n = m.graph.get_mut(self.node).ok_or_else(|| invalid("node does not exist"))?;
        if !n.bindings.iter().any(|b| b.property == self.property) {
            return Err(invalid("property is not bound"));
        }
        self.old = Some(n.bindings.clone());
        n.bindings.retain(|b| b.property != self.property);
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        m.graph.get_mut(self.node).ok_or_else(|| invalid("node does not exist"))?.bindings = old;
        Ok(())
    }
}

/// Sets or clears the mode override of a node (usually a frame).
pub struct SetModeOverride {
    pub node: NodeId,
    pub mode: Option<ModeRef>,
    old: Option<Option<ModeRef>>,
}

impl SetModeOverride {
    pub fn new(node: NodeId, mode: Option<ModeRef>) -> Self {
        Self { node, mode, old: None }
    }
}

impl ModelCommand for SetModeOverride {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        if let Some(r) = self.mode {
            let ok = m.token_collections.iter().any(|c| c.id == r.collection && c.modes.iter().any(|(id, _)| *id == r.mode));
            if !ok {
                return Err(invalid("collection or mode does not exist"));
            }
        }
        let n = m.graph.get_mut(self.node).ok_or_else(|| invalid("node does not exist"))?;
        self.old = Some(std::mem::replace(&mut n.mode_override, self.mode));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        m.graph.get_mut(self.node).ok_or_else(|| invalid("node does not exist"))?.mode_override = old;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{Node, Rgba};

    fn run(c: &mut dyn ModelCommand, m: &mut DocumentModel) {
        c.apply(m).unwrap();
    }

    #[test]
    fn collection_modes_values_bindings_round_trip_with_undo() {
        let mut m = DocumentModel::new();
        let before = m.token_collections.clone();
        let mut create = CreateCollection::new("Theme");
        run(&mut create, &mut m);
        let col = create.collection().unwrap();
        let light = m.token_collections[0].modes[0].0;

        let mut set = SetTokenValue::create(col, "color.bg", light, TokenValue::Color(Rgba::BLACK));
        run(&mut set, &mut m);
        let tok = set.token().unwrap();
        let mut add = AddMode::new(col, "Dark");
        run(&mut add, &mut m);
        let dark = add.mode().unwrap();
        assert_eq!(m.token_collections[0].tokens[0].values.len(), 2);

        let white = TokenValue::Color(Rgba::new(1.0, 1.0, 1.0, 1.0));
        let mut dv = SetTokenValue::new(col, tok, dark, white.clone());
        run(&mut dv, &mut m);
        assert_eq!(m.token_collections[0].tokens[0].values[1].1, white);

        let root = m.graph.root();
        let ab = m.graph.insert(root, 0, Node::artboard("A", Size::new(1.0, 1.0))).unwrap();
        let mut bind = BindProperty::new(ab, "opacity", tok);
        run(&mut bind, &mut m);
        assert_eq!(m.graph.get(ab).unwrap().bindings.len(), 1);
        let mut ov = SetModeOverride::new(ab, Some(ModeRef { collection: col, mode: dark }));
        run(&mut ov, &mut m);
        assert!(m.graph.get(ab).unwrap().mode_override.is_some());
        let mut unbind = UnbindProperty::new(ab, "opacity");
        run(&mut unbind, &mut m);
        assert!(m.graph.get(ab).unwrap().bindings.is_empty());

        unbind.revert(&mut m).unwrap();
        assert_eq!(m.graph.get(ab).unwrap().bindings.len(), 1);
        ov.revert(&mut m).unwrap();
        assert!(m.graph.get(ab).unwrap().mode_override.is_none());
        bind.revert(&mut m).unwrap();
        dv.revert(&mut m).unwrap();
        assert_eq!(m.token_collections[0].tokens[0].values[1].1, TokenValue::Color(Rgba::BLACK));
        add.revert(&mut m).unwrap();
        assert_eq!(m.token_collections[0].modes.len(), 1);
        set.revert(&mut m).unwrap();
        create.revert(&mut m).unwrap();
        assert_eq!(m.token_collections, before);
    }

    #[test]
    fn invalid_inputs_are_rejected_without_changes() {
        let mut m = DocumentModel::new();
        let mut create = CreateCollection::new("T");
        run(&mut create, &mut m);
        let col = create.collection().unwrap();
        let mode = m.token_collections[0].modes[0].0;
        let snapshot = m.token_collections.clone();
        assert!(SetTokenValue::create(col, "a..b", mode, TokenValue::Number(1.0)).apply(&mut m).is_err());
        assert!(SetTokenValue::new(col, TokenId(12345), mode, TokenValue::Number(1.0)).apply(&mut m).is_err());
        assert!(BindProperty::new(m.graph.root(), "fill", TokenId(12345)).apply(&mut m).is_err());
        assert!(SetModeOverride::new(m.graph.root(), Some(ModeRef { collection: col, mode: ModeId(77) })).apply(&mut m).is_err());
        assert_eq!(m.token_collections, snapshot);
    }
}
