//! Prototype commands (Req 46): interactions, flows and variable definitions. Each is a
//! [`ModelCommand`]; an `Err` leaves the model unchanged. Input is checked here, so a stored
//! interaction always has existing targets, valid URLs and well-typed expressions.

use lamina_proto::{check, validate_url};
use lamina_scene::{
    Action, DocumentModel, Expr, Flow, FlowId, Interaction, InteractionId, NodeId, NodeKind, ProtoValue, ProtoVariable,
    Transition, Trigger, VarType, VariableId,
};

use crate::model_edit::ModelCommand;
use crate::{CommandError, Result};

fn invalid(msg: impl Into<String>) -> CommandError {
    CommandError::Invalid(msg.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

fn is_frame(m: &DocumentModel, id: NodeId) -> bool {
    m.graph.get(id).is_some_and(|n| n.kind.is_top_level() || matches!(n.kind, NodeKind::Frame { .. }))
}

fn var_type(m: &DocumentModel, id: VariableId) -> Option<VarType> {
    m.variables.iter().find(|v| v.id == id).map(|v| v.initial.ty())
}

fn expr_uses(e: &Expr, var: VariableId) -> bool {
    match e {
        Expr::Lit(_) => false,
        Expr::Var(v) => *v == var,
        Expr::Not(i) => expr_uses(i, var),
        Expr::Bin(_, l, r) => expr_uses(l, var) || expr_uses(r, var),
    }
}

fn check_trigger(t: &Trigger) -> Result<()> {
    match t {
        Trigger::Key(k) | Trigger::Gamepad(k) if k.trim().is_empty() => Err(invalid("the key or button name is empty")),
        Trigger::ScrollThreshold(px) if !px.is_finite() || *px < 0.0 => Err(invalid("the scroll threshold must be a number of at least 0")),
        _ => Ok(()),
    }
}

fn check_action(m: &DocumentModel, a: &Action) -> Result<()> {
    match a {
        Action::NavigateTo(f) | Action::OpenOverlay(f, _) | Action::SwapOverlay(f) if !is_frame(m, *f) => {
            Err(invalid("the target is not a frame"))
        }
        Action::ChangeVariant(n, _) if !m.graph.get(*n).is_some_and(|n| matches!(n.kind, NodeKind::Instance { .. })) => {
            Err(invalid("Change Variant needs a component instance"))
        }
        Action::ScrollToAnchor(n) if !m.graph.contains(*n) => Err(invalid("the scroll anchor does not exist")),
        Action::OpenUrl(u) => validate_url(u).map_err(invalid),
        Action::SetVariable(v, e) => {
            let want = var_type(m, *v).ok_or_else(|| invalid("the variable does not exist"))?;
            let got = check(e, &|id| var_type(m, id)).map_err(|e| invalid(e.to_string()))?;
            if want == got {
                Ok(())
            } else {
                Err(invalid("the value has a different type from the variable"))
            }
        }
        _ => Ok(()),
    }
}

fn validate(m: &DocumentModel, source: NodeId, trigger: &Trigger, conditions: &[Expr], actions: &[Action]) -> Result<()> {
    if !m.graph.contains(source) {
        return Err(invalid("the interaction source does not exist"));
    }
    check_trigger(trigger)?;
    for c in conditions {
        match check(c, &|id| var_type(m, id)) {
            Ok(VarType::Bool) => {}
            Ok(_) => return Err(invalid("a condition must be true or false")),
            Err(e) => return Err(invalid(e.to_string())),
        }
    }
    actions.iter().try_for_each(|a| check_action(m, a))
}

/// Adds an interaction. Dragging from a node to a frame creates one with `NavigateTo`.
pub struct AddInteraction {
    pub source: NodeId,
    pub trigger: Trigger,
    pub conditions: Vec<Expr>,
    pub actions: Vec<Action>,
    pub transition: Transition,
    id: Option<InteractionId>,
}

impl AddInteraction {
    pub fn new(source: NodeId, trigger: Trigger, conditions: Vec<Expr>, actions: Vec<Action>, transition: Transition) -> Self {
        Self { source, trigger, conditions, actions, transition, id: None }
    }

    /// The id of the created interaction after `apply`.
    pub fn interaction(&self) -> Option<InteractionId> {
        self.id
    }
}

impl ModelCommand for AddInteraction {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        validate(m, self.source, &self.trigger, &self.conditions, &self.actions)?;
        // Redo reuses the id so later commands that refer to it stay valid.
        let id = self.id.unwrap_or_else(|| InteractionId(m.alloc_entity_id()));
        self.id = Some(id);
        m.interactions.push(Interaction {
            id,
            source: self.source,
            trigger: self.trigger.clone(),
            conditions: self.conditions.clone(),
            actions: self.actions.clone(),
            transition: self.transition,
        });
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.id.ok_or_else(not_applied)?;
        m.interactions.retain(|i| i.id != id);
        Ok(())
    }
}

/// Replaces the trigger, conditions, actions and transition of an interaction.
pub struct EditInteraction {
    pub id: InteractionId,
    pub trigger: Trigger,
    pub conditions: Vec<Expr>,
    pub actions: Vec<Action>,
    pub transition: Transition,
    old: Option<Interaction>,
}

impl EditInteraction {
    pub fn new(id: InteractionId, trigger: Trigger, conditions: Vec<Expr>, actions: Vec<Action>, transition: Transition) -> Self {
        Self { id, trigger, conditions, actions, transition, old: None }
    }
}

impl ModelCommand for EditInteraction {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let source = m.interactions.iter().find(|i| i.id == self.id).ok_or_else(|| invalid("the interaction does not exist"))?.source;
        validate(m, source, &self.trigger, &self.conditions, &self.actions)?;
        let it = m.interactions.iter_mut().find(|i| i.id == self.id).ok_or_else(|| invalid("the interaction does not exist"))?;
        self.old = Some(it.clone());
        it.trigger = self.trigger.clone();
        it.conditions = self.conditions.clone();
        it.actions = self.actions.clone();
        it.transition = self.transition;
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let old = self.old.take().ok_or_else(not_applied)?;
        let slot = m.interactions.iter_mut().find(|i| i.id == self.id).ok_or_else(|| invalid("the interaction does not exist"))?;
        *slot = old;
        Ok(())
    }
}

/// Removes an interaction. Undo puts it back at the same position.
pub struct RemoveInteraction {
    pub id: InteractionId,
    saved: Option<(usize, Interaction)>,
}

impl RemoveInteraction {
    pub fn new(id: InteractionId) -> Self {
        Self { id, saved: None }
    }
}

impl ModelCommand for RemoveInteraction {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let at = m.interactions.iter().position(|i| i.id == self.id).ok_or_else(|| invalid("the interaction does not exist"))?;
        self.saved = Some((at, m.interactions.remove(at)));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let (at, it) = self.saved.take().ok_or_else(not_applied)?;
        m.interactions.insert(at.min(m.interactions.len()), it);
        Ok(())
    }
}

/// Adds a named flow. The starting frame is optional and must be a frame.
pub struct AddFlow {
    pub name: String,
    pub start: Option<NodeId>,
    id: Option<FlowId>,
}

impl AddFlow {
    pub fn new(name: impl Into<String>, start: Option<NodeId>) -> Self {
        Self { name: name.into(), start, id: None }
    }

    /// The id of the created flow after `apply`.
    pub fn flow(&self) -> Option<FlowId> {
        self.id
    }
}

impl ModelCommand for AddFlow {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(invalid("a flow needs a name"));
        }
        if m.flows.iter().any(|f| f.name == name) {
            return Err(invalid("a flow with this name already exists"));
        }
        if self.start.is_some_and(|s| !is_frame(m, s)) {
            return Err(invalid("a flow must start at a frame"));
        }
        let id = self.id.unwrap_or_else(|| FlowId(m.alloc_entity_id()));
        self.id = Some(id);
        m.flows.push(Flow { id, name: name.to_owned(), start: self.start });
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let id = self.id.ok_or_else(not_applied)?;
        m.flows.retain(|f| f.id != id);
        Ok(())
    }
}

/// Creates a variable, or with `existing` renames it and changes its initial value. A variable
/// that interactions use keeps its type.
pub struct SetVariableDef {
    pub existing: Option<VariableId>,
    pub name: String,
    pub initial: ProtoValue,
    created: Option<VariableId>,
    old: Option<ProtoVariable>,
}

impl SetVariableDef {
    pub fn create(name: impl Into<String>, initial: ProtoValue) -> Self {
        Self { existing: None, name: name.into(), initial, created: None, old: None }
    }

    pub fn update(id: VariableId, name: impl Into<String>, initial: ProtoValue) -> Self {
        Self { existing: Some(id), name: name.into(), initial, created: None, old: None }
    }

    /// The id of the variable after `apply`.
    pub fn variable(&self) -> Option<VariableId> {
        self.existing.or(self.created)
    }
}

fn variable_in_use(m: &DocumentModel, var: VariableId) -> bool {
    m.interactions.iter().any(|i| {
        i.conditions.iter().any(|c| expr_uses(c, var))
            || i.actions.iter().any(|a| matches!(a, Action::SetVariable(v, e) if *v == var || expr_uses(e, var)))
    })
}

impl ModelCommand for SetVariableDef {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(invalid("a variable needs a name"));
        }
        if let ProtoValue::Number(n) = self.initial {
            if !n.is_finite() {
                return Err(invalid("the initial value must be a finite number"));
            }
        }
        if m.variables.iter().any(|v| v.name == name && Some(v.id) != self.existing) {
            return Err(invalid("a variable with this name already exists"));
        }
        match self.existing {
            Some(id) => {
                let cur = m.variables.iter().find(|v| v.id == id).ok_or_else(|| invalid("the variable does not exist"))?;
                if cur.initial.ty() != self.initial.ty() && variable_in_use(m, id) {
                    return Err(invalid("the variable is used by interactions, so its type cannot change"));
                }
                let slot = m.variables.iter_mut().find(|v| v.id == id).ok_or_else(|| invalid("the variable does not exist"))?;
                self.old = Some(slot.clone());
                slot.name = name.to_owned();
                slot.initial = self.initial.clone();
            }
            None => {
                let id = self.created.unwrap_or_else(|| VariableId(m.alloc_entity_id()));
                self.created = Some(id);
                m.variables.push(ProtoVariable { id, name: name.to_owned(), initial: self.initial.clone() });
            }
        }
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        match self.existing {
            Some(id) => {
                let old = self.old.take().ok_or_else(not_applied)?;
                let slot = m.variables.iter_mut().find(|v| v.id == id).ok_or_else(|| invalid("the variable does not exist"))?;
                *slot = old;
            }
            None => {
                let id = self.created.ok_or_else(not_applied)?;
                m.variables.retain(|v| v.id != id);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_edit::DeleteNodeWithPurge;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{BinOp, Node};

    fn setup() -> (DocumentModel, NodeId, NodeId, NodeId) {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let a = m.graph.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        let b = m.graph.insert(root, 1, Node::artboard("B", Size::new(10.0, 10.0))).unwrap();
        let btn = m.graph.insert(a, 0, Node::group("btn")).unwrap();
        (m, a, b, btn)
    }

    fn add(m: &mut DocumentModel, src: NodeId, actions: Vec<Action>) -> Result<AddInteraction> {
        let mut c = AddInteraction::new(src, Trigger::Click, vec![], actions, Transition::Instant);
        c.apply(m).map(|_| c)
    }

    #[test]
    fn add_edit_remove_and_undo() {
        let (mut m, a, b, btn) = setup();
        let before = m.clone();
        let mut add = add(&mut m, btn, vec![Action::NavigateTo(b)]).unwrap();
        let id = add.interaction().unwrap();
        let with_one = m.clone();

        let mut edit = EditInteraction::new(id, Trigger::Hover, vec![], vec![Action::NavigateTo(a)], Transition::Instant);
        edit.apply(&mut m).unwrap();
        assert_eq!(m.interactions[0].trigger, Trigger::Hover);
        edit.revert(&mut m).unwrap();
        assert_eq!(m, with_one);

        let mut rm = RemoveInteraction::new(id);
        rm.apply(&mut m).unwrap();
        assert!(m.interactions.is_empty());
        rm.revert(&mut m).unwrap();
        assert_eq!(m, with_one);

        add.revert(&mut m).unwrap();
        assert!(m.interactions.is_empty());
        add.apply(&mut m).unwrap();
        assert_eq!(m.interactions[0].id, id);
        assert_ne!(m, before);
    }

    #[test]
    fn invalid_interactions_are_rejected_without_changes() {
        let (mut m, _a, b, btn) = setup();
        let before = m.clone();
        assert!(add(&mut m, btn, vec![Action::NavigateTo(btn)]).is_err());
        assert!(add(&mut m, btn, vec![Action::OpenUrl("file:///x".into())]).is_err());
        assert!(add(&mut m, NodeId(9999), vec![Action::Back]).is_err());
        assert!(add(&mut m, btn, vec![Action::SetVariable(VariableId(1), Expr::Lit(ProtoValue::Bool(true)))]).is_err());
        let mut c = AddInteraction::new(btn, Trigger::Click, vec![Expr::Lit(ProtoValue::Number(1.0))], vec![Action::NavigateTo(b)], Transition::Instant);
        assert!(c.apply(&mut m).is_err());
        let mut c = AddInteraction::new(btn, Trigger::Key(String::new()), vec![], vec![], Transition::Instant);
        assert!(c.apply(&mut m).is_err());
        assert_eq!(m, before);
    }

    #[test]
    fn variables_flows_and_typed_set_variable() {
        let (mut m, a, _b, btn) = setup();
        let mut v = SetVariableDef::create("count", ProtoValue::Number(0.0));
        v.apply(&mut m).unwrap();
        let var = v.variable().unwrap();
        assert!(SetVariableDef::create("count", ProtoValue::Bool(true)).apply(&mut m).is_err());

        let inc = Expr::bin(BinOp::Add, Expr::Var(var), Expr::Lit(ProtoValue::Number(1.0)));
        add(&mut m, btn, vec![Action::SetVariable(var, inc)]).unwrap();
        assert!(add(&mut m, btn, vec![Action::SetVariable(var, Expr::Lit(ProtoValue::Text("x".into())))]).is_err());

        // A variable in use keeps its type but can change its initial value.
        assert!(SetVariableDef::update(var, "count", ProtoValue::Bool(false)).apply(&mut m).is_err());
        let mut upd = SetVariableDef::update(var, "total", ProtoValue::Number(5.0));
        let before = m.clone();
        upd.apply(&mut m).unwrap();
        upd.revert(&mut m).unwrap();
        assert_eq!(m, before);

        let mut f = AddFlow::new("Onboarding", Some(a));
        f.apply(&mut m).unwrap();
        assert_eq!(m.flows.len(), 1);
        assert!(AddFlow::new("Onboarding", None).apply(&mut m).is_err());
        assert!(AddFlow::new("Bad", Some(btn)).apply(&mut m).is_err());
        f.revert(&mut m).unwrap();
        assert!(m.flows.is_empty());
    }

    #[test]
    fn deleting_a_node_removes_its_interactions_and_undo_restores_them() {
        let (mut m, _a, b, btn) = setup();
        add(&mut m, btn, vec![Action::NavigateTo(b)]).unwrap();
        let before = m.clone();
        let mut del = DeleteNodeWithPurge::new(btn);
        del.apply(&mut m).unwrap();
        assert!(m.interactions.is_empty());
        del.revert(&mut m).unwrap();
        assert_eq!(m, before);
        // Deleting the target frame removes the interaction too.
        let mut del = DeleteNodeWithPurge::new(b);
        del.apply(&mut m).unwrap();
        assert!(m.interactions.is_empty());
    }
}
