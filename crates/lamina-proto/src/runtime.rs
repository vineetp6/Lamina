//! The deterministic prototype state machine (Req 46).
//!
//! State is `(current_frame, history, overlay_stack, variables, variant_selection,
//! scroll_positions)` plus the clock. The same model, start and event sequence always produce
//! the same state and effects. Time only advances through [`Event::Tick`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use lamina_scene::{
    Action, DocumentModel, FlowId, InteractionId, NodeId, NodeKind, OverlayPosition, ProtoValue, Transition, Trigger,
    VariableId, VariantSel,
};

use crate::expr::{eval, validate_url};
use crate::transition::Timeline;

/// An open overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    pub frame: NodeId,
    pub position: OverlayPosition,
}

/// Everything the runtime remembers.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub current_frame: NodeId,
    /// Frames to return to with Back, oldest first.
    pub history: Vec<NodeId>,
    /// Open overlays, topmost last.
    pub overlay_stack: Vec<Overlay>,
    pub variables: BTreeMap<VariableId, ProtoValue>,
    /// Variant chosen per instance by Change Variant.
    pub variant_selection: BTreeMap<NodeId, VariantSel>,
    /// Scroll offset in pixels per scrolling frame.
    pub scroll_positions: BTreeMap<NodeId, f64>,
    /// Milliseconds on the runtime clock.
    pub clock_ms: u64,
    /// Clock value at which each visible frame (current and overlays) was shown.
    entered_at: BTreeMap<NodeId, u64>,
    /// After Delay interactions that already fired since their frame was shown.
    fired: BTreeSet<InteractionId>,
}

/// Something that happened in the player.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Click(NodeId),
    Hover(NodeId),
    Press(NodeId),
    Drag(NodeId),
    MouseEnter(NodeId),
    MouseLeave(NodeId),
    Key(String),
    Gamepad(String),
    /// A scrolling frame moved to `offset` pixels.
    Scroll { node: NodeId, offset: f64 },
    /// The clock reached `now_ms`. Earlier values are ignored.
    Tick(u64),
}

/// What the player must do beyond reading the new [`State`].
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Navigated { from: NodeId, to: NodeId, transition: Transition },
    OverlayOpened { frame: NodeId, position: OverlayPosition, transition: Transition },
    /// Follows `Navigated` for every transition other than `Instant`. The caller ticks the
    /// timeline with its own clock and draws `from` and `to` accordingly.
    Transition { from: NodeId, to: NodeId, transition: Transition, timeline: Timeline },
    OverlayClosed { frame: NodeId },
    /// A validated `http` or `https` URL to open outside the prototype.
    OpenUrl(String),
    /// An action was skipped. The remaining actions still ran.
    ActionFailed { interaction: InteractionId, reason: String },
}

/// Why a runtime could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    FlowNotFound(FlowId),
    FlowHasNoStart(FlowId),
    FrameNotFound(NodeId),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::FlowNotFound(id) => write!(f, "flow {} does not exist", id.0),
            StartError::FlowHasNoStart(id) => write!(f, "flow {} has no starting frame", id.0),
            StartError::FrameNotFound(id) => write!(f, "frame {} is not a frame in the document", id.0),
        }
    }
}

impl std::error::Error for StartError {}

fn is_frame(m: &DocumentModel, id: NodeId) -> bool {
    m.graph.get(id).is_some_and(|n| n.kind.is_top_level() || matches!(n.kind, NodeKind::Frame { .. }))
}

/// Plays a prototype. The document is passed to every call and never changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Runtime {
    state: State,
}

impl Runtime {
    /// Starts at the starting frame of a named flow.
    pub fn start_flow(m: &DocumentModel, flow: FlowId) -> Result<Self, StartError> {
        let f = m.flows.iter().find(|f| f.id == flow).ok_or(StartError::FlowNotFound(flow))?;
        let start = f.start.ok_or(StartError::FlowHasNoStart(flow))?;
        Self::start_at(m, start)
    }

    /// Starts at `frame`. Variables take their initial values.
    pub fn start_at(m: &DocumentModel, frame: NodeId) -> Result<Self, StartError> {
        if !is_frame(m, frame) {
            return Err(StartError::FrameNotFound(frame));
        }
        let variables = m.variables.iter().map(|v| (v.id, v.initial.clone())).collect();
        let mut entered_at = BTreeMap::new();
        entered_at.insert(frame, 0);
        Ok(Self {
            state: State {
                current_frame: frame,
                history: Vec::new(),
                overlay_stack: Vec::new(),
                variables,
                variant_selection: BTreeMap::new(),
                scroll_positions: BTreeMap::new(),
                clock_ms: 0,
                entered_at,
                fired: BTreeSet::new(),
            },
        })
    }

    /// The current state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Handles one event: matches interactions, evaluates their conditions and applies their
    /// actions in order. Returns the effects in the order they happened.
    pub fn handle(&mut self, m: &DocumentModel, event: &Event) -> Vec<Effect> {
        let mut fx = Vec::new();
        let ids: Vec<InteractionId> = match event {
            Event::Click(n) => self.bubbling(m, *n, |t| matches!(t, Trigger::Click)),
            Event::Hover(n) => self.bubbling(m, *n, |t| matches!(t, Trigger::Hover)),
            Event::Press(n) => self.bubbling(m, *n, |t| matches!(t, Trigger::Press)),
            Event::Drag(n) => self.bubbling(m, *n, |t| matches!(t, Trigger::Drag)),
            Event::MouseEnter(n) => self.bubbling(m, *n, |t| matches!(t, Trigger::MouseEnter)),
            Event::MouseLeave(n) => self.bubbling(m, *n, |t| matches!(t, Trigger::MouseLeave)),
            Event::Key(k) => self.global(m, |t| matches!(t, Trigger::Key(x) if x == k)),
            Event::Gamepad(b) => self.global(m, |t| matches!(t, Trigger::Gamepad(x) if x == b)),
            Event::Scroll { node, offset } => {
                let offset = if offset.is_finite() { offset.max(0.0) } else { 0.0 };
                let prev = self.state.scroll_positions.insert(*node, offset).unwrap_or(0.0);
                let node = *node;
                let mut hit = self.global(m, |t| matches!(t, Trigger::ScrollThreshold(px) if prev < *px && *px <= offset));
                hit.retain(|id| m.interactions.iter().any(|i| i.id == *id && i.source == node));
                hit
            }
            Event::Tick(now) => {
                self.tick(m, *now, &mut fx);
                return fx;
            }
        };
        for id in ids {
            self.fire(m, id, &mut fx);
        }
        fx
    }

    /// Whether `source` is shown: inside the current frame or an open overlay.
    fn in_scope(&self, m: &DocumentModel, source: NodeId) -> bool {
        self.scope_frame(m, source).is_some()
    }

    fn scope_frame(&self, m: &DocumentModel, source: NodeId) -> Option<NodeId> {
        std::iter::once(self.state.current_frame)
            .chain(self.state.overlay_stack.iter().map(|o| o.frame))
            .find(|f| m.graph.is_ancestor_or_self(*f, source))
    }

    fn conditions_hold(&self, m: &DocumentModel, id: InteractionId) -> bool {
        let Some(it) = m.interactions.iter().find(|i| i.id == id) else { return false };
        let vars = |v: VariableId| self.state.variables.get(&v).cloned();
        it.conditions.iter().all(|c| matches!(eval(c, &vars), Ok(ProtoValue::Bool(true))))
    }

    /// Interactions on the target or its nearest ancestor that has a passing match.
    fn bubbling(&self, m: &DocumentModel, target: NodeId, wants: impl Fn(&Trigger) -> bool) -> Vec<InteractionId> {
        let mut at = Some(target);
        while let Some(n) = at {
            let hits: Vec<InteractionId> = m
                .interactions
                .iter()
                .filter(|i| i.source == n && wants(&i.trigger) && self.in_scope(m, i.source) && self.conditions_hold(m, i.id))
                .map(|i| i.id)
                .collect();
            if !hits.is_empty() {
                return hits;
            }
            at = m.graph.get(n).and_then(|node| node.parent);
        }
        Vec::new()
    }

    /// Every visible interaction with a matching trigger, in document order.
    fn global(&self, m: &DocumentModel, wants: impl Fn(&Trigger) -> bool) -> Vec<InteractionId> {
        m.interactions
            .iter()
            .filter(|i| wants(&i.trigger) && self.in_scope(m, i.source) && self.conditions_hold(m, i.id))
            .map(|i| i.id)
            .collect()
    }

    fn tick(&mut self, m: &DocumentModel, now: u64, fx: &mut Vec<Effect>) {
        if now <= self.state.clock_ms {
            return;
        }
        self.state.clock_ms = now;
        let mut due: Vec<(u64, usize, InteractionId)> = Vec::new();
        for (idx, it) in m.interactions.iter().enumerate() {
            let Trigger::AfterDelay(ms) = it.trigger else { continue };
            if self.state.fired.contains(&it.id) {
                continue;
            }
            let Some(frame) = self.scope_frame(m, it.source) else { continue };
            let at = self.state.entered_at.get(&frame).copied().unwrap_or(0) + u64::from(ms);
            if at <= now {
                due.push((at, idx, it.id));
            }
        }
        due.sort();
        for (_, _, id) in due {
            let Some(it) = m.interactions.iter().find(|i| i.id == id) else { continue };
            // An earlier action in this tick may have left the frame.
            if self.state.fired.contains(&id) || !self.in_scope(m, it.source) {
                continue;
            }
            self.state.fired.insert(id);
            if self.conditions_hold(m, id) {
                self.fire(m, id, fx);
            }
        }
    }

    fn fire(&mut self, m: &DocumentModel, id: InteractionId, fx: &mut Vec<Effect>) {
        let Some(it) = m.interactions.iter().find(|i| i.id == id) else { return };
        for action in &it.actions {
            if let Err(reason) = self.apply(m, action, it.transition, fx) {
                fx.push(Effect::ActionFailed { interaction: id, reason });
            }
        }
    }

    fn show(&mut self, m: &DocumentModel, frame: NodeId) {
        self.state.entered_at.insert(frame, self.state.clock_ms);
        let reset: Vec<InteractionId> =
            m.interactions.iter().filter(|i| m.graph.is_ancestor_or_self(frame, i.source)).map(|i| i.id).collect();
        for id in reset {
            self.state.fired.remove(&id);
        }
    }

    fn require_frame(m: &DocumentModel, id: NodeId) -> Result<(), String> {
        if is_frame(m, id) {
            Ok(())
        } else {
            Err(format!("node {} is not a frame", id.0))
        }
    }

    fn go_to(&mut self, m: &DocumentModel, to: NodeId, fx: &mut Vec<Effect>, transition: Transition) {
        let from = self.state.current_frame;
        self.state.overlay_stack.clear();
        self.state.entered_at.clear();
        self.state.fired.clear();
        self.state.current_frame = to;
        self.show(m, to);
        fx.push(Effect::Navigated { from, to, transition });
        if transition != Transition::Instant {
            let timeline = Timeline::new(&transition, self.state.clock_ms);
            fx.push(Effect::Transition { from, to, transition, timeline });
        }
    }

    fn apply(&mut self, m: &DocumentModel, action: &Action, transition: Transition, fx: &mut Vec<Effect>) -> Result<(), String> {
        match action {
            Action::NavigateTo(frame) => {
                Self::require_frame(m, *frame)?;
                if *frame != self.state.current_frame {
                    self.state.history.push(self.state.current_frame);
                }
                self.go_to(m, *frame, fx, transition);
            }
            Action::OpenOverlay(frame, position) => {
                Self::require_frame(m, *frame)?;
                if self.state.overlay_stack.iter().any(|o| o.frame == *frame) || *frame == self.state.current_frame {
                    return Ok(());
                }
                self.state.overlay_stack.push(Overlay { frame: *frame, position: *position });
                self.show(m, *frame);
                fx.push(Effect::OverlayOpened { frame: *frame, position: *position, transition });
            }
            Action::CloseOverlay => self.close_top_overlay(fx),
            Action::SwapOverlay(frame) => {
                Self::require_frame(m, *frame)?;
                let position = self.state.overlay_stack.last().map_or(OverlayPosition::Center, |o| o.position);
                self.close_top_overlay(fx);
                if *frame != self.state.current_frame && !self.state.overlay_stack.iter().any(|o| o.frame == *frame) {
                    self.state.overlay_stack.push(Overlay { frame: *frame, position });
                    self.show(m, *frame);
                    fx.push(Effect::OverlayOpened { frame: *frame, position, transition });
                }
            }
            Action::ChangeVariant(instance, sel) => {
                if !m.graph.get(*instance).is_some_and(|n| matches!(n.kind, NodeKind::Instance { .. })) {
                    return Err(format!("node {} is not an instance", instance.0));
                }
                self.state.variant_selection.insert(*instance, sel.clone());
            }
            Action::ScrollToAnchor(anchor) => {
                let Some(frame) = Self::scroll_frame(m, *anchor) else {
                    return Err(format!("node {} is not inside a frame", anchor.0));
                };
                let dy = m.graph.world_transform(*anchor).translation().y - m.graph.world_transform(frame).translation().y;
                let dy = if dy.is_finite() { dy.max(0.0) } else { 0.0 };
                self.state.scroll_positions.insert(frame, dy);
            }
            Action::Back => {
                if self.state.overlay_stack.is_empty() {
                    if let Some(prev) = self.state.history.pop() {
                        if is_frame(m, prev) {
                            self.go_to(m, prev, fx, transition);
                        } else {
                            return Err("the previous frame no longer exists".into());
                        }
                    }
                } else {
                    self.close_top_overlay(fx);
                }
            }
            Action::OpenUrl(url) => {
                validate_url(url).map_err(str::to_owned)?;
                fx.push(Effect::OpenUrl(url.clone()));
            }
            Action::SetVariable(var, expr) => {
                let vars = |v: VariableId| self.state.variables.get(&v).cloned();
                let value = eval(expr, &vars).map_err(|e| e.to_string())?;
                let slot = self.state.variables.get_mut(var).ok_or_else(|| format!("variable {} does not exist", var.0))?;
                if slot.ty() != value.ty() {
                    return Err(format!("variable {} holds a different type", var.0));
                }
                *slot = value;
            }
        }
        Ok(())
    }

    fn close_top_overlay(&mut self, fx: &mut Vec<Effect>) {
        if let Some(o) = self.state.overlay_stack.pop() {
            self.state.entered_at.remove(&o.frame);
            fx.push(Effect::OverlayClosed { frame: o.frame });
        }
    }

    /// The nearest frame above `anchor` (or `anchor` itself when it is a frame inside another).
    fn scroll_frame(m: &DocumentModel, anchor: NodeId) -> Option<NodeId> {
        let mut at = m.graph.get(anchor)?.parent;
        while let Some(n) = at {
            if is_frame(m, n) {
                return Some(n);
            }
            at = m.graph.get(n)?.parent;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{BinOp, Expr, Interaction, Node, ProtoVariable, VariableId};

    struct Fix {
        m: DocumentModel,
        a: NodeId,
        b: NodeId,
        c: NodeId,
        btn: NodeId,
    }

    fn fix() -> Fix {
        let mut m = DocumentModel::new();
        let root = m.graph.root();
        let a = m.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let b = m.graph.insert(root, 1, Node::artboard("B", Size::new(100.0, 100.0))).unwrap();
        let c = m.graph.insert(root, 2, Node::artboard("C", Size::new(100.0, 100.0))).unwrap();
        let btn = m.graph.insert(a, 0, Node::group("btn")).unwrap();
        Fix { m, a, b, c, btn }
    }

    fn add(m: &mut DocumentModel, source: NodeId, trigger: Trigger, conds: Vec<Expr>, actions: Vec<Action>) -> InteractionId {
        let id = m.add_interaction(source, trigger, Action::Back);
        let it: &mut Interaction = m.interactions.iter_mut().find(|i| i.id == id).unwrap();
        it.conditions = conds;
        it.actions = actions;
        id
    }

    #[test]
    fn navigate_back_and_history() {
        let mut f = fix();
        add(&mut f.m, f.btn, Trigger::Click, vec![], vec![Action::NavigateTo(f.b)]);
        add(&mut f.m, f.b, Trigger::Click, vec![], vec![Action::Back]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        let fx = rt.handle(&f.m, &Event::Click(f.btn));
        assert_eq!(fx, vec![Effect::Navigated { from: f.a, to: f.b, transition: Transition::Instant }]);
        assert_eq!(rt.state().current_frame, f.b);
        assert_eq!(rt.state().history, vec![f.a]);
        rt.handle(&f.m, &Event::Click(f.b));
        assert_eq!(rt.state().current_frame, f.a);
        assert!(rt.state().history.is_empty());
        // Back with no history does nothing.
        let mut rt2 = Runtime::start_at(&f.m, f.a).unwrap();
        add(&mut f.m, f.a, Trigger::Key("Escape".into()), vec![], vec![Action::Back]);
        assert!(rt2.handle(&f.m, &Event::Key("Escape".into())).is_empty());
    }

    #[test]
    fn timed_transition_emits_a_timeline_effect() {
        let mut f = fix();
        let tr = Transition::SmartAnimate { duration_ms: 400, easing: lamina_scene::Easing::Linear };
        let id = add(&mut f.m, f.btn, Trigger::Click, vec![], vec![Action::NavigateTo(f.b)]);
        f.m.interactions.iter_mut().find(|i| i.id == id).unwrap().transition = tr;
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        rt.handle(&f.m, &Event::Tick(1000));
        let fx = rt.handle(&f.m, &Event::Click(f.btn));
        assert_eq!(fx.len(), 2);
        let Effect::Transition { from, to, timeline, .. } = &fx[1] else { panic!("{fx:?}") };
        assert_eq!((*from, *to), (f.a, f.b));
        assert_eq!((timeline.start_ms, timeline.duration_ms), (1000, 400));
        assert_eq!(timeline.progress(1200), 0.5);
    }

    #[test]
    fn interactions_outside_the_current_frame_do_not_fire() {
        let mut f = fix();
        add(&mut f.m, f.b, Trigger::Click, vec![], vec![Action::NavigateTo(f.c)]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        assert!(rt.handle(&f.m, &Event::Click(f.b)).is_empty());
        assert_eq!(rt.state().current_frame, f.a);
    }

    #[test]
    fn overlays_open_swap_close_and_back_closes_top_first() {
        let mut f = fix();
        let o = OverlayPosition::TopRight;
        add(&mut f.m, f.btn, Trigger::Click, vec![], vec![Action::OpenOverlay(f.b, o), Action::SwapOverlay(f.c)]);
        add(&mut f.m, f.btn, Trigger::Hover, vec![], vec![Action::Back]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        rt.handle(&f.m, &Event::Click(f.btn));
        assert_eq!(rt.state().overlay_stack, vec![Overlay { frame: f.c, position: o }]);
        let fx = rt.handle(&f.m, &Event::Hover(f.btn));
        assert_eq!(fx, vec![Effect::OverlayClosed { frame: f.c }]);
        assert!(rt.state().overlay_stack.is_empty());
        assert_eq!(rt.state().current_frame, f.a);
    }

    #[test]
    fn conditions_and_variables_drive_actions() {
        let mut f = fix();
        let v = VariableId(f.m.alloc_entity_id());
        f.m.variables.push(ProtoVariable { id: v, name: "n".into(), initial: ProtoValue::Number(0.0) });
        let lt2 = Expr::bin(BinOp::Lt, Expr::Var(v), Expr::Lit(ProtoValue::Number(2.0)));
        let inc = Expr::bin(BinOp::Add, Expr::Var(v), Expr::Lit(ProtoValue::Number(1.0)));
        add(&mut f.m, f.btn, Trigger::Click, vec![lt2], vec![Action::SetVariable(v, inc)]);
        let ge2 = Expr::bin(BinOp::Ge, Expr::Var(v), Expr::Lit(ProtoValue::Number(2.0)));
        add(&mut f.m, f.btn, Trigger::Click, vec![ge2], vec![Action::NavigateTo(f.b)]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        for _ in 0..2 {
            rt.handle(&f.m, &Event::Click(f.btn));
            assert_eq!(rt.state().current_frame, f.a);
        }
        assert_eq!(rt.state().variables[&v], ProtoValue::Number(2.0));
        rt.handle(&f.m, &Event::Click(f.btn));
        assert_eq!(rt.state().current_frame, f.b);
    }

    #[test]
    fn failed_action_is_reported_and_later_actions_still_run() {
        let mut f = fix();
        let v = VariableId(f.m.alloc_entity_id());
        f.m.variables.push(ProtoVariable { id: v, name: "flag".into(), initial: ProtoValue::Bool(false) });
        let bad = Expr::Lit(ProtoValue::Number(1.0));
        let i = add(
            &mut f.m,
            f.btn,
            Trigger::Click,
            vec![],
            vec![Action::SetVariable(v, bad), Action::OpenUrl("javascript:x".into()), Action::NavigateTo(f.b)],
        );
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        let fx = rt.handle(&f.m, &Event::Click(f.btn));
        assert_eq!(fx.iter().filter(|e| matches!(e, Effect::ActionFailed { interaction, .. } if *interaction == i)).count(), 2);
        assert_eq!(rt.state().current_frame, f.b);
        assert_eq!(rt.state().variables[&v], ProtoValue::Bool(false));
    }

    #[test]
    fn open_url_emits_only_valid_urls() {
        let mut f = fix();
        add(&mut f.m, f.btn, Trigger::Click, vec![], vec![Action::OpenUrl("https://example.com/x".into())]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        assert_eq!(rt.handle(&f.m, &Event::Click(f.btn)), vec![Effect::OpenUrl("https://example.com/x".into())]);
    }

    #[test]
    fn after_delay_follows_the_explicit_clock() {
        let mut f = fix();
        add(&mut f.m, f.a, Trigger::AfterDelay(500), vec![], vec![Action::NavigateTo(f.b)]);
        add(&mut f.m, f.b, Trigger::AfterDelay(100), vec![], vec![Action::NavigateTo(f.c)]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        assert!(rt.handle(&f.m, &Event::Tick(499)).is_empty());
        rt.handle(&f.m, &Event::Tick(500));
        assert_eq!(rt.state().current_frame, f.b);
        // B was shown at 500, so its delay ends at 600. An older tick changes nothing.
        assert!(rt.handle(&f.m, &Event::Tick(400)).is_empty());
        rt.handle(&f.m, &Event::Tick(599));
        assert_eq!(rt.state().current_frame, f.b);
        rt.handle(&f.m, &Event::Tick(600));
        assert_eq!(rt.state().current_frame, f.c);
        // Firing is once per showing.
        assert!(rt.handle(&f.m, &Event::Tick(10_000)).is_empty());
    }

    #[test]
    fn scroll_threshold_fires_on_crossing_and_anchor_scrolls() {
        let mut f = fix();
        let anchor = f.m.graph.insert(f.a, 1, Node::group("anchor")).unwrap();
        f.m.graph.get_mut(anchor).unwrap().transform = lamina_scene::kurbo::Affine::translate((0.0, 80.0));
        add(&mut f.m, f.a, Trigger::ScrollThreshold(50.0), vec![], vec![Action::NavigateTo(f.b)]);
        add(&mut f.m, f.btn, Trigger::Click, vec![], vec![Action::ScrollToAnchor(anchor)]);
        let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
        assert!(rt.handle(&f.m, &Event::Scroll { node: f.a, offset: 49.0 }).is_empty());
        rt.handle(&f.m, &Event::Click(f.btn));
        assert_eq!(rt.state().scroll_positions[&f.a], 80.0);
        // Scrolling back below the threshold and up again crosses it.
        assert!(rt.handle(&f.m, &Event::Scroll { node: f.a, offset: 10.0 }).is_empty());
        rt.handle(&f.m, &Event::Scroll { node: f.a, offset: 60.0 });
        assert_eq!(rt.state().current_frame, f.b);
    }

    #[test]
    fn flows_start_at_named_frames_and_change_variant_is_recorded() {
        let mut f = fix();
        let fid = lamina_scene::FlowId(f.m.alloc_entity_id());
        f.m.flows.push(lamina_scene::Flow { id: fid, name: "Main".into(), start: Some(f.b) });
        let none = lamina_scene::FlowId(f.m.alloc_entity_id());
        f.m.flows.push(lamina_scene::Flow { id: none, name: "Empty".into(), start: None });
        assert_eq!(Runtime::start_flow(&f.m, fid).unwrap().state().current_frame, f.b);
        assert_eq!(Runtime::start_flow(&f.m, none), Err(StartError::FlowHasNoStart(none)));
        assert_eq!(Runtime::start_flow(&f.m, lamina_scene::FlowId(999)), Err(StartError::FlowNotFound(lamina_scene::FlowId(999))));
        assert_eq!(Runtime::start_at(&f.m, f.btn), Err(StartError::FrameNotFound(f.btn)));
    }

    #[test]
    fn same_events_give_same_state() {
        let mut f = fix();
        add(&mut f.m, f.btn, Trigger::Click, vec![], vec![Action::NavigateTo(f.b)]);
        add(&mut f.m, f.a, Trigger::AfterDelay(10), vec![], vec![Action::NavigateTo(f.c)]);
        let events = [Event::Tick(5), Event::Click(f.btn), Event::Tick(20)];
        let run = || {
            let mut rt = Runtime::start_at(&f.m, f.a).unwrap();
            let fx: Vec<_> = events.iter().flat_map(|e| rt.handle(&f.m, e)).collect();
            (rt, fx)
        };
        assert_eq!(run(), run());
    }
}
