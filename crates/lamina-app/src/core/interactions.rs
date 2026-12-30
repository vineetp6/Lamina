//! Interaction authoring bridge (Req 46, 47): interactions, variables and flows.
//!
//! Every edit is a `ModelCommand` from `lamina-doc::proto_cmd`, so it is validated there and is
//! undoable. The DTOs mirror the scene types in a flat shape the UI can edit. Conditions are
//! shown as `variable op literal`; any other expression stored in a file is kept untouched when
//! the interaction is edited and is counted in `other_conditions`.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::proto_cmd::{AddFlow, AddInteraction, EditInteraction, RemoveInteraction, SetVariableDef};
use lamina_layout::connectors::node_world_rect;
use lamina_scene::kurbo::Point;
use lamina_scene::{
    Action, BinOp, Direction, Easing, Expr, FlowId, Interaction, InteractionId, NodeKind, OverlayPosition, ProtoValue,
    Transition, Trigger, VariableId, VariantSel,
};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::model::{take, ModelProbe};
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

fn id32(v: u64) -> Result<u32> {
    u32::try_from(v).map_err(|_| BridgeError::internal("an identifier is too large for the UI"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum TriggerDto {
    Click,
    Hover,
    Press,
    Drag,
    Key { name: String },
    Gamepad { button: String },
    AfterDelay { ms: u32 },
    ScrollThreshold { px: f64 },
    MouseEnter,
    MouseLeave,
}

impl From<TriggerDto> for Trigger {
    fn from(t: TriggerDto) -> Self {
        match t {
            TriggerDto::Click => Self::Click,
            TriggerDto::Hover => Self::Hover,
            TriggerDto::Press => Self::Press,
            TriggerDto::Drag => Self::Drag,
            TriggerDto::Key { name } => Self::Key(name),
            TriggerDto::Gamepad { button } => Self::Gamepad(button),
            TriggerDto::AfterDelay { ms } => Self::AfterDelay(ms),
            TriggerDto::ScrollThreshold { px } => Self::ScrollThreshold(px),
            TriggerDto::MouseEnter => Self::MouseEnter,
            TriggerDto::MouseLeave => Self::MouseLeave,
        }
    }
}

impl From<&Trigger> for TriggerDto {
    fn from(t: &Trigger) -> Self {
        match t {
            Trigger::Click => Self::Click,
            Trigger::Hover => Self::Hover,
            Trigger::Press => Self::Press,
            Trigger::Drag => Self::Drag,
            Trigger::Key(k) => Self::Key { name: k.clone() },
            Trigger::Gamepad(b) => Self::Gamepad { button: b.clone() },
            Trigger::AfterDelay(ms) => Self::AfterDelay { ms: *ms },
            Trigger::ScrollThreshold(px) => Self::ScrollThreshold { px: *px },
            Trigger::MouseEnter => Self::MouseEnter,
            Trigger::MouseLeave => Self::MouseLeave,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum ProtoValueDto {
    Bool { value: bool },
    Number { value: f64 },
    Text { value: String },
}

impl From<ProtoValueDto> for ProtoValue {
    fn from(v: ProtoValueDto) -> Self {
        match v {
            ProtoValueDto::Bool { value } => Self::Bool(value),
            ProtoValueDto::Number { value } => Self::Number(value),
            ProtoValueDto::Text { value } => Self::Text(value),
        }
    }
}

impl From<&ProtoValue> for ProtoValueDto {
    fn from(v: &ProtoValue) -> Self {
        match v {
            ProtoValue::Bool(b) => Self::Bool { value: *b },
            ProtoValue::Number(n) => Self::Number { value: *n },
            ProtoValue::Text(t) => Self::Text { value: t.clone() },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CompareDto {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

impl From<CompareDto> for BinOp {
    fn from(c: CompareDto) -> Self {
        match c {
            CompareDto::Eq => Self::Eq,
            CompareDto::Ne => Self::Ne,
            CompareDto::Lt => Self::Lt,
            CompareDto::Gt => Self::Gt,
            CompareDto::Le => Self::Le,
            CompareDto::Ge => Self::Ge,
        }
    }
}

fn compare_of(op: BinOp) -> Option<CompareDto> {
    Some(match op {
        BinOp::Eq => CompareDto::Eq,
        BinOp::Ne => CompareDto::Ne,
        BinOp::Lt => CompareDto::Lt,
        BinOp::Gt => CompareDto::Gt,
        BinOp::Le => CompareDto::Le,
        BinOp::Ge => CompareDto::Ge,
        _ => return None,
    })
}

/// `variable op value`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ConditionDto {
    pub variable: u32,
    pub op: CompareDto,
    pub value: ProtoValueDto,
}

impl ConditionDto {
    fn to_expr(&self) -> Expr {
        Expr::bin(self.op.into(), Expr::Var(VariableId(u64::from(self.variable))), Expr::Lit(self.value.clone().into()))
    }

    fn from_expr(e: &Expr) -> Option<Self> {
        let Expr::Bin(op, l, r) = e else { return None };
        match (l.as_ref(), r.as_ref()) {
            (Expr::Var(v), Expr::Lit(lit)) => {
                Some(Self { variable: u32::try_from(v.0).ok()?, op: compare_of(*op)?, value: lit.into() })
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum OverlayPositionDto {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Manual { x: f64, y: f64 },
}

impl From<OverlayPositionDto> for OverlayPosition {
    fn from(p: OverlayPositionDto) -> Self {
        match p {
            OverlayPositionDto::Center => Self::Center,
            OverlayPositionDto::Top => Self::Top,
            OverlayPositionDto::Bottom => Self::Bottom,
            OverlayPositionDto::Left => Self::Left,
            OverlayPositionDto::Right => Self::Right,
            OverlayPositionDto::TopLeft => Self::TopLeft,
            OverlayPositionDto::TopRight => Self::TopRight,
            OverlayPositionDto::BottomLeft => Self::BottomLeft,
            OverlayPositionDto::BottomRight => Self::BottomRight,
            OverlayPositionDto::Manual { x, y } => Self::Manual { x, y },
        }
    }
}

impl From<OverlayPosition> for OverlayPositionDto {
    fn from(p: OverlayPosition) -> Self {
        match p {
            OverlayPosition::Center => Self::Center,
            OverlayPosition::Top => Self::Top,
            OverlayPosition::Bottom => Self::Bottom,
            OverlayPosition::Left => Self::Left,
            OverlayPosition::Right => Self::Right,
            OverlayPosition::TopLeft => Self::TopLeft,
            OverlayPosition::TopRight => Self::TopRight,
            OverlayPosition::BottomLeft => Self::BottomLeft,
            OverlayPosition::BottomRight => Self::BottomRight,
            OverlayPosition::Manual { x, y } => Self::Manual { x, y },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VariantPairDto {
    pub axis: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum ActionDto {
    NavigateTo { target: NodeIdDto },
    OpenOverlay { target: NodeIdDto, position: OverlayPositionDto },
    CloseOverlay,
    SwapOverlay { target: NodeIdDto },
    ChangeVariant { target: NodeIdDto, selection: Vec<VariantPairDto> },
    ScrollToAnchor { target: NodeIdDto },
    Back,
    OpenUrl { url: String },
    SetVariable { variable: u32, value: ProtoValueDto },
}

impl From<ActionDto> for Action {
    fn from(a: ActionDto) -> Self {
        match a {
            ActionDto::NavigateTo { target } => Self::NavigateTo(node_id_in(target)),
            ActionDto::OpenOverlay { target, position } => Self::OpenOverlay(node_id_in(target), position.into()),
            ActionDto::CloseOverlay => Self::CloseOverlay,
            ActionDto::SwapOverlay { target } => Self::SwapOverlay(node_id_in(target)),
            ActionDto::ChangeVariant { target, selection } => Self::ChangeVariant(
                node_id_in(target),
                VariantSel { selection: selection.into_iter().map(|p| (p.axis, p.value)).collect() },
            ),
            ActionDto::ScrollToAnchor { target } => Self::ScrollToAnchor(node_id_in(target)),
            ActionDto::Back => Self::Back,
            ActionDto::OpenUrl { url } => Self::OpenUrl(url),
            ActionDto::SetVariable { variable, value } => {
                Self::SetVariable(VariableId(u64::from(variable)), Expr::Lit(value.into()))
            }
        }
    }
}

/// `None` for a `SetVariable` whose value is an expression, which the editor cannot show.
fn action_out(a: &Action) -> Result<Option<ActionDto>> {
    Ok(Some(match a {
        Action::NavigateTo(n) => ActionDto::NavigateTo { target: node_id_out(*n)? },
        Action::OpenOverlay(n, p) => ActionDto::OpenOverlay { target: node_id_out(*n)?, position: (*p).into() },
        Action::CloseOverlay => ActionDto::CloseOverlay,
        Action::SwapOverlay(n) => ActionDto::SwapOverlay { target: node_id_out(*n)? },
        Action::ChangeVariant(n, sel) => ActionDto::ChangeVariant {
            target: node_id_out(*n)?,
            selection: sel.selection.iter().map(|(a, v)| VariantPairDto { axis: a.clone(), value: v.clone() }).collect(),
        },
        Action::ScrollToAnchor(n) => ActionDto::ScrollToAnchor { target: node_id_out(*n)? },
        Action::Back => ActionDto::Back,
        Action::OpenUrl(u) => ActionDto::OpenUrl { url: u.clone() },
        Action::SetVariable(v, Expr::Lit(lit)) => ActionDto::SetVariable { variable: id32(v.0)?, value: lit.into() },
        Action::SetVariable(..) => return Ok(None),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum DirectionDto {
    Left,
    Right,
    Up,
    Down,
}

impl From<DirectionDto> for Direction {
    fn from(d: DirectionDto) -> Self {
        match d {
            DirectionDto::Left => Self::Left,
            DirectionDto::Right => Self::Right,
            DirectionDto::Up => Self::Up,
            DirectionDto::Down => Self::Down,
        }
    }
}

impl From<Direction> for DirectionDto {
    fn from(d: Direction) -> Self {
        match d {
            Direction::Left => Self::Left,
            Direction::Right => Self::Right,
            Direction::Up => Self::Up,
            Direction::Down => Self::Down,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum EasingDto {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier { x1: f64, y1: f64, x2: f64, y2: f64 },
    Spring { mass: f64, stiffness: f64, damping: f64 },
}

impl From<EasingDto> for Easing {
    fn from(e: EasingDto) -> Self {
        match e {
            EasingDto::Linear => Self::Linear,
            EasingDto::Ease => Self::Ease,
            EasingDto::EaseIn => Self::EaseIn,
            EasingDto::EaseOut => Self::EaseOut,
            EasingDto::EaseInOut => Self::EaseInOut,
            EasingDto::CubicBezier { x1, y1, x2, y2 } => Self::CubicBezier { x1, y1, x2, y2 },
            EasingDto::Spring { mass, stiffness, damping } => Self::Spring { mass, stiffness, damping },
        }
    }
}

impl From<Easing> for EasingDto {
    fn from(e: Easing) -> Self {
        match e {
            Easing::Linear => Self::Linear,
            Easing::Ease => Self::Ease,
            Easing::EaseIn => Self::EaseIn,
            Easing::EaseOut => Self::EaseOut,
            Easing::EaseInOut => Self::EaseInOut,
            Easing::CubicBezier { x1, y1, x2, y2 } => Self::CubicBezier { x1, y1, x2, y2 },
            Easing::Spring { mass, stiffness, damping } => Self::Spring { mass, stiffness, damping },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TransitionKindDto {
    Instant,
    Dissolve,
    SlideIn,
    SlideOut,
    Push,
    SmartAnimate,
}

/// A transition with every parameter present. `direction` is used by the slide and push kinds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TransitionDto {
    pub kind: TransitionKindDto,
    pub direction: DirectionDto,
    pub duration_ms: u32,
    pub easing: EasingDto,
}

impl From<TransitionDto> for Transition {
    fn from(t: TransitionDto) -> Self {
        let (direction, duration_ms, easing) = (t.direction.into(), t.duration_ms, t.easing.into());
        match t.kind {
            TransitionKindDto::Instant => Self::Instant,
            TransitionKindDto::Dissolve => Self::Dissolve { duration_ms, easing },
            TransitionKindDto::SlideIn => Self::SlideIn { direction, duration_ms, easing },
            TransitionKindDto::SlideOut => Self::SlideOut { direction, duration_ms, easing },
            TransitionKindDto::Push => Self::Push { direction, duration_ms, easing },
            TransitionKindDto::SmartAnimate => Self::SmartAnimate { duration_ms, easing },
        }
    }
}

impl From<Transition> for TransitionDto {
    fn from(t: Transition) -> Self {
        let (duration_ms, easing) = (t.duration_ms(), t.easing().into());
        let (kind, direction) = match t {
            Transition::Instant => (TransitionKindDto::Instant, Direction::Left),
            Transition::Dissolve { .. } => (TransitionKindDto::Dissolve, Direction::Left),
            Transition::SlideIn { direction, .. } => (TransitionKindDto::SlideIn, direction),
            Transition::SlideOut { direction, .. } => (TransitionKindDto::SlideOut, direction),
            Transition::Push { direction, .. } => (TransitionKindDto::Push, direction),
            Transition::SmartAnimate { .. } => (TransitionKindDto::SmartAnimate, Direction::Left),
        };
        Self { kind, direction: direction.into(), duration_ms, easing }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InteractionDto {
    pub id: u32,
    pub source: NodeIdDto,
    pub source_name: String,
    pub trigger: TriggerDto,
    pub conditions: Vec<ConditionDto>,
    /// Stored conditions the editor cannot show. They are kept when the interaction is edited.
    pub other_conditions: u32,
    pub actions: Vec<ActionDto>,
    /// Actions the editor cannot show (a variable set from an expression). Also kept on edit.
    pub other_actions: u32,
    pub transition: TransitionDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct VariableDto {
    pub id: u32,
    pub name: String,
    pub initial: ProtoValueDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowDto {
    pub id: u32,
    pub name: String,
    pub start: Option<NodeIdDto>,
}

fn is_frame(k: &NodeKind) -> bool {
    k.is_top_level() || matches!(k, NodeKind::Frame { .. })
}

impl AppCore {
    fn interaction_dto(&self, i: &Interaction) -> Result<InteractionDto> {
        let mut conditions = Vec::new();
        let mut other_conditions = 0u32;
        for c in &i.conditions {
            match ConditionDto::from_expr(c) {
                Some(d) => conditions.push(d),
                None => other_conditions += 1,
            }
        }
        let mut actions = Vec::new();
        let mut other_actions = 0u32;
        for a in &i.actions {
            match action_out(a)? {
                Some(d) => actions.push(d),
                None => other_actions += 1,
            }
        }
        Ok(InteractionDto {
            id: id32(i.id.0)?,
            source: node_id_out(i.source)?,
            source_name: self.doc.graph.get(i.source).map(|n| n.name.clone()).unwrap_or_default(),
            trigger: (&i.trigger).into(),
            conditions,
            other_conditions,
            actions,
            other_actions,
            transition: i.transition.into(),
        })
    }

    /// Every interaction, in the order they were made.
    pub fn interactions_list(&self) -> Result<Vec<InteractionDto>> {
        self.model.model.interactions.iter().map(|i| self.interaction_dto(i)).collect()
    }

    /// The smallest visible node under a world point. With `frames_only`, only frames,
    /// artboards and pages count, which is what a drag target must be.
    pub fn interaction_node_at(&self, x: f64, y: f64, frames_only: bool) -> Result<Option<NodeIdDto>> {
        if !x.is_finite() || !y.is_finite() {
            return Err(BridgeError::invalid("the point must be finite"));
        }
        let p = Point::new(x, y);
        let g = &self.doc.graph;
        let hit = g
            .iter()
            .filter(|n| n.visible && n.id != g.root() && (!frames_only || is_frame(&n.kind)))
            .filter(|n| !matches!(n.kind, NodeKind::Connector { .. } | NodeKind::Section { .. }))
            .filter_map(|n| node_world_rect(g, n.id).map(|r| (n.id, r)))
            .filter(|(_, r)| r.contains(p))
            .min_by(|a, b| a.1.area().total_cmp(&b.1.area()));
        hit.map(|(id, _)| node_id_out(id)).transpose()
    }

    /// Dragging from `source` to a frame: a Click that navigates there with no transition.
    pub fn interaction_connect(&mut self, source: NodeIdDto, target: NodeIdDto) -> Result<u32> {
        self.interaction_add(
            source,
            TriggerDto::Click,
            Vec::new(),
            vec![ActionDto::NavigateTo { target }],
            Transition::Instant.into(),
        )
    }

    pub fn interaction_add(
        &mut self,
        source: NodeIdDto,
        trigger: TriggerDto,
        conditions: Vec<ConditionDto>,
        actions: Vec<ActionDto>,
        transition: TransitionDto,
    ) -> Result<u32> {
        let cmd = AddInteraction::new(
            node_id_in(source),
            trigger.into(),
            conditions.iter().map(ConditionDto::to_expr).collect(),
            actions.into_iter().map(Into::into).collect(),
            transition.into(),
        );
        let (probe, out) = ModelProbe::new(cmd, AddInteraction::interaction);
        self.run_model_cmd(Box::new(probe))?;
        let id = take(&out).flatten().ok_or_else(|| BridgeError::internal("the interaction was not created"))?;
        id32(id.0)
    }

    /// Replaces trigger, conditions, actions and transition. Conditions and actions the editor
    /// cannot show are kept after the ones sent.
    pub fn interaction_edit(
        &mut self,
        id: u32,
        trigger: TriggerDto,
        conditions: Vec<ConditionDto>,
        actions: Vec<ActionDto>,
        transition: TransitionDto,
    ) -> Result<()> {
        let existing = self
            .model
            .model
            .interactions
            .iter()
            .find(|i| i.id.0 == u64::from(id))
            .cloned()
            .ok_or_else(|| BridgeError::invalid("the interaction does not exist"))?;
        let mut exprs: Vec<Expr> = conditions.iter().map(ConditionDto::to_expr).collect();
        exprs.extend(existing.conditions.iter().filter(|c| ConditionDto::from_expr(c).is_none()).cloned());
        let mut acts: Vec<Action> = actions.into_iter().map(Into::into).collect();
        acts.extend(existing.actions.iter().filter(|a| matches!(a, Action::SetVariable(_, e) if !matches!(e, Expr::Lit(_)))).cloned());
        self.run_model_cmd(Box::new(EditInteraction::new(InteractionId(u64::from(id)), trigger.into(), exprs, acts, transition.into())))
    }

    pub fn interaction_remove(&mut self, id: u32) -> Result<()> {
        self.run_model_cmd(Box::new(RemoveInteraction::new(InteractionId(u64::from(id)))))
    }

    pub fn variables_list(&self) -> Result<Vec<VariableDto>> {
        self.model
            .model
            .variables
            .iter()
            .map(|v| Ok(VariableDto { id: id32(v.id.0)?, name: v.name.clone(), initial: (&v.initial).into() }))
            .collect()
    }

    /// Creates a variable, or with `id` updates its name and starting value.
    pub fn variable_set(&mut self, id: Option<u32>, name: String, initial: ProtoValueDto) -> Result<u32> {
        let initial: ProtoValue = initial.into();
        let cmd = match id {
            Some(i) => SetVariableDef::update(VariableId(u64::from(i)), name, initial),
            None => SetVariableDef::create(name, initial),
        };
        let (probe, out) = ModelProbe::new(cmd, SetVariableDef::variable);
        self.run_model_cmd(Box::new(probe))?;
        let v = take(&out).flatten().ok_or_else(|| BridgeError::internal("the variable was not saved"))?;
        id32(v.0)
    }

    pub fn flows_list(&self) -> Result<Vec<FlowDto>> {
        self.model
            .model
            .flows
            .iter()
            .map(|f| Ok(FlowDto { id: id32(f.id.0)?, name: f.name.clone(), start: f.start.map(node_id_out).transpose()? }))
            .collect()
    }

    /// Adds a flow that starts at `start`.
    pub fn flow_add(&mut self, name: String, start: Option<NodeIdDto>) -> Result<u32> {
        let (probe, out) = ModelProbe::new(AddFlow::new(name, start.map(node_id_in)), AddFlow::flow);
        self.run_model_cmd(Box::new(probe))?;
        let f: FlowId = take(&out).flatten().ok_or_else(|| BridgeError::internal("the flow was not created"))?;
        id32(f.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::{Affine, Size};
    use lamina_scene::Node;

    fn frame(c: &mut AppCore, x: f64, size: f64) -> NodeIdDto {
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(size, size), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((x, 0.0));
        node_id_out(c.doc.graph.insert(board, 0, n).unwrap()).unwrap()
    }

    #[test]
    fn dragging_to_a_frame_creates_a_navigation_that_undoes() {
        let mut c = AppCore::new();
        let (a, b) = (frame(&mut c, 0.0, 100.0), frame(&mut c, 300.0, 100.0));
        assert_eq!(c.interaction_node_at(310.0, 10.0, true).unwrap(), Some(b));
        assert_eq!(c.interaction_node_at(9000.0, 0.0, true).unwrap(), None);
        let id = c.interaction_connect(a, b).unwrap();
        let list = c.interactions_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].id, list[0].source, list[0].trigger.clone()), (id, a, TriggerDto::Click));
        assert_eq!(list[0].actions, vec![ActionDto::NavigateTo { target: b }]);
        c.undo_any().unwrap();
        assert!(c.interactions_list().unwrap().is_empty());
        c.redo_any().unwrap();
        assert_eq!(c.interactions_list().unwrap().len(), 1);
    }

    #[test]
    fn edit_uses_variables_conditions_and_transitions() {
        let mut c = AppCore::new();
        let (a, b) = (frame(&mut c, 0.0, 100.0), frame(&mut c, 300.0, 100.0));
        let flag = c.variable_set(None, "open".into(), ProtoValueDto::Bool { value: false }).unwrap();
        let id = c.interaction_connect(a, b).unwrap();
        let slide = TransitionDto { kind: TransitionKindDto::SlideIn, direction: DirectionDto::Up, duration_ms: 250, easing: EasingDto::EaseOut };
        c.interaction_edit(
            id,
            TriggerDto::Key { name: "Enter".into() },
            vec![ConditionDto { variable: flag, op: CompareDto::Eq, value: ProtoValueDto::Bool { value: false } }],
            vec![
                ActionDto::SetVariable { variable: flag, value: ProtoValueDto::Bool { value: true } },
                ActionDto::NavigateTo { target: b },
            ],
            slide,
        )
        .unwrap();
        let got = c.interactions_list().unwrap().remove(0);
        assert_eq!((got.conditions.len(), got.actions.len(), got.transition), (1, 2, slide));
        assert_eq!(got.trigger, TriggerDto::Key { name: "Enter".into() });
        // A type mismatch is refused and leaves the interaction alone.
        let bad = ActionDto::SetVariable { variable: flag, value: ProtoValueDto::Number { value: 1.0 } };
        assert!(c.interaction_edit(id, TriggerDto::Click, vec![], vec![bad], Transition::Instant.into()).is_err());
        assert_eq!(c.interactions_list().unwrap().remove(0), got);
        c.interaction_remove(id).unwrap();
        assert!(c.interactions_list().unwrap().is_empty());
    }

    #[test]
    fn flows_and_variables_round_trip() {
        let mut c = AppCore::new();
        let a = frame(&mut c, 0.0, 100.0);
        let f = c.flow_add("Onboarding".into(), Some(a)).unwrap();
        assert_eq!(c.flows_list().unwrap(), vec![FlowDto { id: f, name: "Onboarding".into(), start: Some(a) }]);
        let v = c.variable_set(None, "count".into(), ProtoValueDto::Number { value: 1.0 }).unwrap();
        c.variable_set(Some(v), "total".into(), ProtoValueDto::Number { value: 2.0 }).unwrap();
        let vars = c.variables_list().unwrap();
        assert_eq!((vars.len(), vars[0].name.as_str()), (1, "total"));
    }
}
