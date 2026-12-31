//! Play Mode bridge (Req 48).
//!
//! Playing works on a snapshot: [`AppCore::play_snapshot`] clones the document model once, and
//! the [`PlaySession`] built from it owns that clone. Nothing the player does reaches the open
//! document, so closing Play Mode leaves it unchanged by construction. The session is not part
//! of [`AppCore`], so rendering a played frame does not hold the editor's lock.
//!
//! Frames are drawn offscreen with the same scene builder and Vello renderer as the canvas and
//! sent to the play window as RGBA8 (base64) for a canvas element. A second window surface is
//! not used: the editor window's surface sits behind a transparent web view, and the play
//! window is an ordinary opaque web view.
//!
//! The runtime from `lamina-proto` decides what happens. This module turns pointer, key and
//! wheel input into runtime events, runs transitions on the runtime clock with the
//! `Timeline`, `composite` and `smart_animate` of that crate, and draws the result.

mod stage;

use std::collections::BTreeMap;

use lamina_doc::SetPlayBehavior;
use lamina_proto::{composite, smart_animate, snapshot, Effect, Event, NodeOverride, Runtime, Snapshot, Timeline};
use lamina_render::{play_layout, Bezel, OffscreenRenderer, PlayLayer, PlayLayout, RenderOptions, SceneBuilder, ScaleMode};
use lamina_scene::kurbo::{Point, Size, Vec2};
use lamina_scene::{AbsolutePin, DocumentModel, FlowId, NodeId, NodeKind, OverflowMode, OverlayPosition, PositionMode, ProtoValue, Rgba, Transition, Trigger, VariantSel};
use lamina_system::bindings::BindingResolver;
use serde::{Deserialize, Serialize};
use specta::Type;

use self::stage::{add_clips, apply_overrides, bake_layout, clamped_offset, hide, hit, max_scroll, place, scrollers_at, Scrolls, Undo};
use super::autolayout::AbsolutePinDto;
use super::AppCore;
use crate::dto::{node_id_in, node_id_out, NodeIdDto};
use crate::error::{BridgeError, ErrorCode};

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest side of the play image in pixels.
const MAX_SIDE: u32 = 2048;
/// Smallest side of the play image in pixels.
const MIN_SIDE: u32 = 64;
/// Pointer travel in pixels after which a press becomes a drag or a scroll.
const DRAG_PX: f64 = 4.0;
/// Alpha of the scrim under an overlay.
const OVERLAY_SCRIM: f32 = 0.35;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BezelDto {
    #[default]
    None,
    Phone,
    Tablet,
    Desktop,
}

impl From<BezelDto> for Bezel {
    fn from(b: BezelDto) -> Self {
        match b {
            BezelDto::None => Bezel::None,
            BezelDto::Phone => Bezel::Phone,
            BezelDto::Tablet => Bezel::Tablet,
            BezelDto::Desktop => Bezel::Desktop,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ScaleModeDto {
    #[default]
    Fit,
    Fill,
}

impl From<ScaleModeDto> for ScaleMode {
    fn from(s: ScaleModeDto) -> Self {
        match s {
            ScaleModeDto::Fit => ScaleMode::Fit,
            ScaleModeDto::Fill => ScaleMode::Fill,
        }
    }
}

/// How the play window shows the prototype.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlayOptionsDto {
    pub bezel: BezelDto,
    pub scale: ScaleModeDto,
    /// Size of the play canvas in pixels. Clamped to what a frame image may be.
    pub width: u32,
    pub height: u32,
}

/// Where Play Mode starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PlayStartDto {
    /// The starting frame of a flow.
    Flow { id: u32 },
    /// A frame, whether or not a flow starts there.
    Frame { id: NodeIdDto },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlayFlowDto {
    pub id: u32,
    pub name: String,
    /// Starting frame, `null` when the flow has none yet (it cannot be played).
    pub start: Option<NodeIdDto>,
    pub start_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlayFrameInfoDto {
    pub id: NodeIdDto,
    pub name: String,
    pub depth: u32,
}

/// What the start picker offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlayTargetsDto {
    pub flows: Vec<PlayFlowDto>,
    pub frames: Vec<PlayFrameInfoDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlayVariableDto {
    pub name: String,
    pub value: String,
}

/// The runtime state the play window shows next to the prototype.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlayStateDto {
    pub current_frame: NodeIdDto,
    pub current_name: String,
    pub overlays: u32,
    pub can_go_back: bool,
    pub transitioning: bool,
    pub variables: Vec<PlayVariableDto>,
}

/// One drawn frame as straight RGBA8 rows, base64 encoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlayFrameDto {
    pub width: u32,
    pub height: u32,
    pub rgba: String,
}

/// The answer to every play command. `frame` is present only when the image changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlayUpdateDto {
    pub frame: Option<PlayFrameDto>,
    pub state: PlayStateDto,
    /// Things the player cannot do itself or that failed: links to open and skipped actions.
    pub messages: Vec<String>,
}

/// Input from the play window. Positions are pixels of the play canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum PlayEventDto {
    PointerDown { x: f64, y: f64 },
    PointerUp { x: f64, y: f64 },
    PointerMove { x: f64, y: f64 },
    PointerLeave,
    Wheel { x: f64, y: f64, dx: f64, dy: f64 },
    Key { key: String },
    Gamepad { button: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum OverflowDto {
    Visible,
    ScrollY,
    ScrollX,
    ScrollBoth,
}

impl From<OverflowDto> for OverflowMode {
    fn from(o: OverflowDto) -> Self {
        match o {
            OverflowDto::Visible => OverflowMode::Visible,
            OverflowDto::ScrollY => OverflowMode::ScrollY,
            OverflowDto::ScrollX => OverflowMode::ScrollX,
            OverflowDto::ScrollBoth => OverflowMode::ScrollBoth,
        }
    }
}

impl From<OverflowMode> for OverflowDto {
    fn from(o: OverflowMode) -> Self {
        match o {
            OverflowMode::Visible => OverflowDto::Visible,
            OverflowMode::ScrollY => OverflowDto::ScrollY,
            OverflowMode::ScrollX => OverflowDto::ScrollX,
            OverflowMode::ScrollBoth => OverflowDto::ScrollBoth,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PositionDto {
    Static,
    Sticky,
    Fixed,
}

impl From<PositionDto> for PositionMode {
    fn from(p: PositionDto) -> Self {
        match p {
            PositionDto::Static => PositionMode::Static,
            PositionDto::Sticky => PositionMode::Sticky,
            PositionDto::Fixed => PositionMode::Fixed,
        }
    }
}

impl From<PositionMode> for PositionDto {
    fn from(p: PositionMode) -> Self {
        match p {
            PositionMode::Static => PositionDto::Static,
            PositionMode::Sticky => PositionDto::Sticky,
            PositionMode::Fixed => PositionDto::Fixed,
        }
    }
}

/// How a node scrolls or sticks while playing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlayBehaviorDto {
    pub overflow: OverflowDto,
    pub position: PositionDto,
    pub inset: Option<AbsolutePinDto>,
}

// ----- base64 -------------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub(crate) fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn show(v: &ProtoValue) -> String {
    match v {
        ProtoValue::Bool(b) => b.to_string(),
        ProtoValue::Number(n) => n.to_string(),
        ProtoValue::Text(t) => t.clone(),
    }
}

fn millis(now: f64) -> u64 {
    if now.is_finite() && now > 0.0 {
        now.round() as u64
    } else {
        0
    }
}

// ----- the session --------------------------------------------------------------------------

/// A transition that is running.
struct ActiveTransition {
    from: NodeId,
    to: NodeId,
    transition: Transition,
    timeline: Timeline,
    from_snap: Snapshot,
    to_snap: Snapshot,
    /// Layers of the outgoing frame that Smart Animate moves over to the incoming frame.
    hidden: Vec<NodeId>,
}

/// A pointer press in progress.
struct Down {
    target: Option<NodeId>,
    /// Scroll containers under the pointer, innermost first.
    scrollers: Vec<NodeId>,
    start: Point,
    last: Point,
    moved: bool,
    drag_sent: bool,
}

/// A running prototype. It owns its copy of the document.
pub struct PlaySession {
    model: DocumentModel,
    builder: SceneBuilder,
    gpu: Option<OffscreenRenderer>,
    rt: Runtime,
    bezel: Bezel,
    mode: ScaleMode,
    window: Size,
    scrolls: Scrolls,
    transition: Option<ActiveTransition>,
    down: Option<Down>,
    /// The node whose enter, leave and hover interactions the pointer is currently over.
    hover: Option<NodeId>,
    applied_variants: BTreeMap<NodeId, VariantSel>,
    dirty: bool,
    messages: Vec<String>,
}

fn clamp_side(v: u32) -> f64 {
    f64::from(v.clamp(MIN_SIDE, MAX_SIDE))
}

impl PlaySession {
    /// Starts playing a snapshot. The snapshot's graph is prepared for playing here: layout
    /// is solved and clipping frames get their clips.
    pub fn start(mut model: DocumentModel, builder: SceneBuilder, start: PlayStartDto, options: PlayOptionsDto) -> Result<Self> {
        bake_layout(&mut model.graph);
        add_clips(&mut model.graph);
        let rt = match start {
            PlayStartDto::Flow { id } => Runtime::start_flow(&model, FlowId(u64::from(id))),
            PlayStartDto::Frame { id } => Runtime::start_at(&model, node_id_in(id)),
        }
        .map_err(|e| BridgeError::invalid(e.to_string()))?;
        Ok(Self {
            model,
            builder,
            gpu: None,
            rt,
            bezel: options.bezel.into(),
            mode: options.scale.into(),
            window: Size::new(clamp_side(options.width), clamp_side(options.height)),
            scrolls: Scrolls::new(),
            transition: None,
            down: None,
            hover: None,
            applied_variants: BTreeMap::new(),
            dirty: true,
            messages: Vec::new(),
        })
    }

    /// Changes bezel, scaling or the canvas size. The next update carries a new image.
    pub fn set_options(&mut self, options: PlayOptionsDto) {
        self.bezel = options.bezel.into();
        self.mode = options.scale.into();
        self.window = Size::new(clamp_side(options.width), clamp_side(options.height));
        self.dirty = true;
    }

    /// The runtime, for tests and for reading state.
    pub fn runtime(&self) -> &Runtime {
        &self.rt
    }

    /// The prepared snapshot graph.
    pub fn graph(&self) -> &lamina_scene::SceneGraph {
        &self.model.graph
    }

    pub fn is_transitioning(&self) -> bool {
        self.transition.is_some()
    }

    /// Scroll offset of a container, as drawn.
    pub fn scroll_offset(&self, node: NodeId) -> Vec2 {
        clamped_offset(&self.model.graph, node, &self.scrolls)
    }

    // ----- state -----------------------------------------------------------------------------

    pub fn state_dto(&self) -> Result<PlayStateDto> {
        let st = self.rt.state();
        let name = |id: NodeId| self.model.graph.get(id).map(|n| n.name.clone()).unwrap_or_default();
        Ok(PlayStateDto {
            current_frame: node_id_out(st.current_frame)?,
            current_name: name(st.current_frame),
            overlays: u32::try_from(st.overlay_stack.len()).unwrap_or(u32::MAX),
            can_go_back: !st.history.is_empty(),
            transitioning: self.transition.is_some(),
            variables: self
                .model
                .variables
                .iter()
                .filter_map(|v| st.variables.get(&v.id).map(|val| PlayVariableDto { name: v.name.clone(), value: show(val) }))
                .collect(),
        })
    }

    /// Takes what the player must show or report since the last call.
    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.messages)
    }

    /// Whether the image changed since it was last taken.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    // ----- runtime events --------------------------------------------------------------------

    fn dispatch(&mut self, e: &Event) {
        let fx = self.rt.handle(&self.model, e);
        self.absorb(fx);
        self.dirty = true;
    }

    fn absorb(&mut self, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::Navigated { .. } => {
                    self.transition = None;
                    self.hover = None;
                }
                Effect::Transition { from, to, transition, timeline } => self.begin_transition(from, to, transition, timeline),
                Effect::OverlayOpened { .. } | Effect::OverlayClosed { .. } => {}
                Effect::OpenUrl(url) => self.messages.push(format!("Link: {url}")),
                Effect::ActionFailed { reason, .. } => self.messages.push(format!("Action skipped: {reason}")),
            }
        }
        self.sync_variants();
        self.sync_scroll_from_runtime();
    }

    fn begin_transition(&mut self, from: NodeId, to: NodeId, transition: Transition, timeline: Timeline) {
        let from_snap = snapshot(&self.model, from);
        let to_snap = snapshot(&self.model, to);
        let hidden = if matches!(transition, Transition::SmartAnimate { .. }) { matched_layers(&from_snap, &to_snap, &self.model) } else { Vec::new() };
        self.transition = Some(ActiveTransition { from, to, transition, timeline, from_snap, to_snap, hidden });
    }

    /// Writes variant choices of Change Variant into the snapshot's instances.
    fn sync_variants(&mut self) {
        let chosen: Vec<(NodeId, VariantSel)> =
            self.rt.state().variant_selection.iter().filter(|(k, v)| self.applied_variants.get(*k) != Some(*v)).map(|(k, v)| (*k, v.clone())).collect();
        for (id, sel) in chosen {
            if let Some(NodeKind::Instance { variant, .. }) = self.model.graph.get_mut(id).map(|n| &mut n.kind) {
                variant.clone_from(&sel);
            }
            self.applied_variants.insert(id, sel);
        }
    }

    /// Adopts scroll positions the runtime set itself (Scroll To Anchor).
    fn sync_scroll_from_runtime(&mut self) {
        for (node, y) in self.rt.state().scroll_positions.iter() {
            let cur = self.scrolls.get(node).copied().unwrap_or(Vec2::ZERO);
            if (cur.y - *y).abs() > 1e-9 {
                let max = max_scroll(&self.model.graph, *node);
                self.scrolls.insert(*node, Vec2::new(cur.x, y.clamp(0.0, max.y.max(0.0))));
                self.dirty = true;
            }
        }
    }

    /// Advances the runtime clock. Time-based interactions fire and transitions progress.
    pub fn tick(&mut self, now_ms: f64) {
        let now = millis(now_ms);
        let fx = self.rt.handle(&self.model, &Event::Tick(now));
        if !fx.is_empty() {
            self.dirty = true;
        }
        self.absorb(fx);
        let clock = self.rt.state().clock_ms;
        if let Some(t) = &self.transition {
            self.dirty = true;
            if t.timeline.is_done(clock) {
                self.transition = None;
            }
        }
    }

    // ----- layers ----------------------------------------------------------------------------

    fn frame_dims(&self, id: NodeId) -> Size {
        self.model.graph.get(id).and_then(stage::frame_size).unwrap_or(Size::new(1.0, 1.0))
    }

    /// The frames drawn now, bottom to top.
    fn layers(&self) -> Vec<PlayLayer> {
        let st = self.rt.state();
        if let Some(t) = &self.transition {
            let p = t.timeline.progress(st.clock_ms);
            let size = self.frame_dims(t.to);
            let c = composite(&t.transition, p, size.width, size.height);
            let smart = matches!(t.transition, Transition::SmartAnimate { .. });
            let out = PlayLayer { frame: t.from, dx: c.outgoing.dx, dy: c.outgoing.dy, alpha: c.outgoing.alpha, background: true, scrim: 0.0 };
            // The incoming frame of Smart Animate leaves the outgoing background in place, so
            // layers that only fade out stay visible against it.
            let inc = PlayLayer { frame: t.to, dx: c.incoming.dx, dy: c.incoming.dy, alpha: c.incoming.alpha, background: !smart, scrim: 0.0 };
            return if c.incoming_on_top { vec![out, inc] } else { vec![inc, out] };
        }
        let base = st.current_frame;
        let base_size = self.frame_dims(base);
        let mut v = vec![PlayLayer::shown(base)];
        for o in &st.overlay_stack {
            let size = self.frame_dims(o.frame);
            let (dx, dy) = overlay_offset(o.position, base_size, size);
            v.push(PlayLayer { frame: o.frame, dx, dy, alpha: 1.0, background: true, scrim: OVERLAY_SCRIM });
        }
        v
    }

    fn layout(&self) -> PlayLayout {
        let frame = match &self.transition {
            Some(t) => self.frame_dims(t.to),
            None => self.frame_dims(self.rt.state().current_frame),
        };
        play_layout(self.window, frame, self.bezel, self.mode)
    }

    /// Writes the state of this moment into the snapshot graph. The caller must call
    /// `Undo::restore` before the graph is used for anything else.
    fn stage(&mut self, layers: &[PlayLayer], undo: &mut Undo) {
        if let Some(t) = &self.transition {
            if matches!(t.transition, Transition::SmartAnimate { .. }) {
                let p = t.timeline.progress(self.rt.state().clock_ms);
                let overrides: Vec<NodeOverride> = smart_animate(&t.from_snap, &t.to_snap, p);
                apply_overrides(&mut self.model.graph, &overrides, undo);
                hide(&mut self.model.graph, &t.hidden, undo);
            }
        }
        for l in layers {
            place(&mut self.model.graph, l.frame, &self.scrolls, undo);
        }
    }

    // ----- pointer ---------------------------------------------------------------------------

    /// The node under a canvas position and the scroll containers around it, innermost first.
    fn target_at(&mut self, x: f64, y: f64) -> (Option<NodeId>, Vec<NodeId>) {
        if self.transition.is_some() {
            return (None, Vec::new());
        }
        let layout = self.layout();
        let Some(pf) = layout.to_frame(Point::new(x, y)) else { return (None, Vec::new()) };
        let layers = self.layers();
        let mut undo = Undo::default();
        self.stage(&layers, &mut undo);
        let g = &self.model.graph;
        let mut result = (None, Vec::new());
        // Overlays are modal: only the topmost one answers while any is open.
        let candidates: Vec<&PlayLayer> = if layers.len() > 1 { layers.last().into_iter().collect() } else { layers.iter().collect() };
        for l in candidates {
            let q = Point::new(pf.x - l.dx, pf.y - l.dy);
            let pw = g.world_transform(l.frame) * q;
            if let Some(h) = hit(g, l.frame, pw) {
                result = (Some(h), scrollers_at(g, l.frame, pw));
                break;
            }
        }
        undo.restore(&mut self.model.graph);
        result
    }

    /// The nearest node at or above `target` that has a hover, enter or leave interaction.
    fn hover_source(&self, target: Option<NodeId>) -> Option<NodeId> {
        let mut at = target;
        while let Some(n) = at {
            if self.model.interactions.iter().any(|i| i.source == n && matches!(i.trigger, Trigger::Hover | Trigger::MouseEnter | Trigger::MouseLeave)) {
                return Some(n);
            }
            at = self.model.graph.get(n).and_then(|node| node.parent);
        }
        None
    }

    fn set_hover(&mut self, now: Option<NodeId>) {
        if now == self.hover {
            return;
        }
        if let Some(old) = self.hover.take() {
            self.dispatch(&Event::MouseLeave(old));
        }
        if let Some(n) = now {
            self.dispatch(&Event::MouseEnter(n));
            self.dispatch(&Event::Hover(n));
        }
        self.hover = now;
    }

    /// Scrolls a container by `d` frame units. Returns whether it moved.
    fn scroll_by(&mut self, node: NodeId, d: Vec2) -> bool {
        let max = max_scroll(&self.model.graph, node);
        let cur = self.scrolls.get(&node).copied().unwrap_or(Vec2::ZERO);
        let new = Vec2::new((cur.x + d.x).clamp(0.0, max.x), (cur.y + d.y).clamp(0.0, max.y));
        if new == cur || !new.x.is_finite() || !new.y.is_finite() {
            return false;
        }
        self.scrolls.insert(node, new);
        self.dispatch(&Event::Scroll { node, offset: new.y });
        true
    }

    /// The first container that can still move in the direction of `d`.
    fn movable_scroller(&self, scrollers: &[NodeId], d: Vec2) -> Option<NodeId> {
        scrollers.iter().copied().find(|s| {
            let max = max_scroll(&self.model.graph, *s);
            let cur = self.scrolls.get(s).copied().unwrap_or(Vec2::ZERO);
            (d.x != 0.0 && max.x > 0.0 && (cur.x + d.x).clamp(0.0, max.x) != cur.x) || (d.y != 0.0 && max.y > 0.0 && (cur.y + d.y).clamp(0.0, max.y) != cur.y)
        })
    }

    /// Whether any of the containers has content to scroll to.
    fn has_scroll_range(&self, scrollers: &[NodeId]) -> bool {
        scrollers.iter().any(|s| {
            let m = max_scroll(&self.model.graph, *s);
            m.x > 0.0 || m.y > 0.0
        })
    }

    /// Handles one input from the play window at the clock value `now_ms`.
    pub fn event(&mut self, e: &PlayEventDto, now_ms: f64) {
        self.tick(now_ms);
        match e {
            PlayEventDto::PointerDown { x, y } => {
                let (target, scrollers) = self.target_at(*x, *y);
                if let Some(t) = target {
                    self.dispatch(&Event::Press(t));
                }
                self.down = Some(Down { target, scrollers, start: Point::new(*x, *y), last: Point::new(*x, *y), moved: false, drag_sent: false });
            }
            PlayEventDto::PointerMove { x, y } => {
                if let Some(mut d) = self.down.take() {
                    let p = Point::new(*x, *y);
                    if !d.moved && (p - d.start).hypot() > DRAG_PX {
                        d.moved = true;
                    }
                    if d.moved {
                        // Dragging inside a scroll container scrolls it, like touch. Elsewhere it
                        // is a Drag on the pressed node.
                        let scale = self.layout().scale;
                        let delta = Vec2::new((d.last.x - p.x) / scale, (d.last.y - p.y) / scale);
                        if let Some(s) = self.movable_scroller(&d.scrollers, delta) {
                            self.scroll_by(s, delta);
                        } else if !self.has_scroll_range(&d.scrollers) {
                            if let (Some(t), false) = (d.target, d.drag_sent) {
                                d.drag_sent = true;
                                self.dispatch(&Event::Drag(t));
                            }
                        }
                    }
                    d.last = p;
                    self.down = Some(d);
                } else {
                    let (target, _) = self.target_at(*x, *y);
                    let src = self.hover_source(target);
                    self.set_hover(src);
                }
            }
            PlayEventDto::PointerUp { x, y } => {
                if let Some(d) = self.down.take() {
                    let (target, _) = self.target_at(*x, *y);
                    if !d.moved {
                        if let (Some(t), Some(u)) = (d.target, target) {
                            // A click ends on the node it began on, or inside it.
                            if t == u || self.model.graph.is_ancestor_or_self(t, u) || self.model.graph.is_ancestor_or_self(u, t) {
                                self.dispatch(&Event::Click(t));
                            }
                        }
                    }
                    let src = self.hover_source(target);
                    self.set_hover(src);
                }
            }
            PlayEventDto::PointerLeave => {
                self.down = None;
                self.set_hover(None);
            }
            PlayEventDto::Wheel { x, y, dx, dy } => {
                let (_, scrollers) = self.target_at(*x, *y);
                let scale = self.layout().scale;
                let d = Vec2::new(finite(*dx) / scale, finite(*dy) / scale);
                if let Some(s) = self.movable_scroller(&scrollers, d) {
                    self.scroll_by(s, d);
                }
            }
            PlayEventDto::Key { key } => self.dispatch(&Event::Key(key.clone())),
            PlayEventDto::Gamepad { button } => self.dispatch(&Event::Gamepad(button.clone())),
        }
    }

    /// The answer to a play command: the state, the messages since the last answer and, when the
    /// picture changed (or `force` is set), a freshly drawn frame.
    pub fn update(&mut self, force: bool) -> Result<PlayUpdateDto> {
        let changed = self.take_dirty() || force;
        let frame = if changed { Some(self.render()?) } else { None };
        Ok(PlayUpdateDto { frame, state: self.state_dto()?, messages: self.take_messages() })
    }

    // ----- drawing ---------------------------------------------------------------------------

    /// Draws the current moment as straight RGBA8. Needs a GPU adapter, hardware or software.
    pub fn render(&mut self) -> Result<PlayFrameDto> {
        if self.gpu.is_none() {
            self.gpu = OffscreenRenderer::try_new();
        }
        let layout = self.layout();
        let layers = self.layers();
        let mut undo = Undo::default();
        self.stage(&layers, &mut undo);
        let opts = RenderOptions { pixel_grid: false, background: Rgba::new(0.09, 0.09, 0.10, 1.0), artboard_fill: Rgba::new(1.0, 1.0, 1.0, 1.0), show_production: false };
        let result = match self.gpu.as_mut() {
            Some(gpu) => gpu.render_play(&mut self.builder, &self.model.graph, &layers, &layout, &opts),
            None => Err("Play Mode needs a graphics adapter (hardware or software) and none was found".to_owned()),
        };
        undo.restore(&mut self.model.graph);
        let rgba = result.map_err(|e| BridgeError::new(ErrorCode::Render, e))?;
        Ok(PlayFrameDto { width: layout.window.width as u32, height: layout.window.height as u32, rgba: base64(&rgba) })
    }
}

fn finite(v: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Where an overlay's top-left corner goes inside the frame it opens over.
fn overlay_offset(pos: OverlayPosition, base: Size, o: Size) -> (f64, f64) {
    let (cx, cy) = ((base.width - o.width) / 2.0, (base.height - o.height) / 2.0);
    let (r, b) = (base.width - o.width, base.height - o.height);
    match pos {
        OverlayPosition::Center => (cx, cy),
        OverlayPosition::Top => (cx, 0.0),
        OverlayPosition::Bottom => (cx, b),
        OverlayPosition::Left => (0.0, cy),
        OverlayPosition::Right => (r, cy),
        OverlayPosition::TopLeft => (0.0, 0.0),
        OverlayPosition::TopRight => (r, 0.0),
        OverlayPosition::BottomLeft => (0.0, b),
        OverlayPosition::BottomRight => (r, b),
        OverlayPosition::Manual { x, y } => (finite(x), finite(y)),
    }
}

/// Layers of the outgoing frame whose whole subtree has a partner in the incoming frame. The
/// incoming frame draws them, so the outgoing frame must not draw them as well.
fn matched_layers(from: &Snapshot, to: &Snapshot, m: &DocumentModel) -> Vec<NodeId> {
    let at_zero = smart_animate(from, to, 0.0);
    let unmatched: std::collections::BTreeSet<NodeId> = from.layers.iter().map(|l| l.node).filter(|n| at_zero.iter().any(|o| o.node == *n)).collect();
    let in_from: std::collections::BTreeSet<NodeId> = from.layers.iter().map(|l| l.node).collect();
    let subtree_matched = |id: NodeId| {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if unmatched.contains(&n) {
                return false;
            }
            if let Some(node) = m.graph.get(n) {
                stack.extend(node.children.iter().copied());
            }
        }
        true
    };
    let mut hidden = Vec::new();
    let mut stack: Vec<NodeId> = from.layers.iter().map(|l| l.node).filter(|n| m.graph.get(*n).and_then(|x| x.parent).is_none_or(|p| !in_from.contains(&p))).collect();
    while let Some(n) = stack.pop() {
        if unmatched.contains(&n) {
            // Its own layer fades out, but a matched child still moves over.
        } else if subtree_matched(n) {
            hidden.push(n);
            continue;
        }
        if let Some(node) = m.graph.get(n) {
            stack.extend(node.children.iter().copied());
        }
    }
    hidden
}

// ----- AppCore side -------------------------------------------------------------------------

impl AppCore {
    /// The flows and frames the start picker offers.
    pub fn play_targets(&self) -> Result<PlayTargetsDto> {
        let g = &self.doc.graph;
        let m = &self.model.model;
        let flows = m
            .flows
            .iter()
            .map(|f| {
                Ok(PlayFlowDto {
                    id: u32::try_from(f.id.0).map_err(|_| BridgeError::internal("a flow id does not fit the bridge"))?,
                    name: f.name.clone(),
                    start: f.start.filter(|s| g.get(*s).is_some()).map(node_id_out).transpose()?,
                    start_name: f.start.and_then(|s| g.get(s)).map(|n| n.name.clone()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut frames = Vec::new();
        let mut stack: Vec<(NodeId, u32)> = g.get(g.root()).map(|r| r.children.iter().rev().map(|c| (*c, 0)).collect()).unwrap_or_default();
        while let Some((id, depth)) = stack.pop() {
            let Some(n) = g.get(id) else { continue };
            if matches!(n.kind, NodeKind::Artboard { .. } | NodeKind::Frame { .. }) {
                frames.push(PlayFrameInfoDto { id: node_id_out(id)?, name: n.name.clone(), depth });
            }
            stack.extend(n.children.iter().rev().map(|c| (*c, depth + 1)));
        }
        Ok(PlayTargetsDto { flows, frames })
    }

    /// A copy of the open document for playing, with token bindings resolved, and a scene
    /// builder with the document's raster, bitmap and text sources. The document itself is only
    /// read.
    pub fn play_snapshot(&mut self) -> (DocumentModel, SceneBuilder) {
        let mut model = self.with_model(|m| m.clone());
        let mut resolver = BindingResolver::new();
        let resolved = lamina_render::graph_with_tokens(&model, &mut resolver).0.into_owned();
        model.graph = resolved;
        let mut builder = SceneBuilder::new();
        super::raster::attach_raster_to(&mut builder, &self.raster);
        super::smartcontainer::attach_mockups_to(&mut builder, &self.raster);
        builder.set_text_styles(model.styles.clone());
        (model, builder)
    }

    /// Play Mode settings of a node.
    pub fn play_behavior_get(&self, id: NodeIdDto) -> Result<PlayBehaviorDto> {
        let nid = self.ux_node(id)?;
        let it = &self.doc.graph.get(nid).map(|n| n.layout_item.clone()).unwrap_or_default();
        Ok(PlayBehaviorDto {
            overflow: it.overflow.into(),
            position: it.position.into(),
            inset: it.inset.map(|p| AbsolutePinDto { left: p.left, right: p.right, top: p.top, bottom: p.bottom }),
        })
    }

    /// Sets how a node scrolls or sticks while playing, as one history step.
    pub fn play_behavior_set(&mut self, id: NodeIdDto, behavior: PlayBehaviorDto) -> Result<()> {
        let nid = self.ux_node(id)?;
        let inset = behavior.inset.map(|p| AbsolutePin { left: p.left, right: p.right, top: p.top, bottom: p.bottom });
        self.run_edit(Box::new(SetPlayBehavior::new(nid, behavior.overflow.into(), behavior.position.into(), inset)))
    }

    /// A value that changes whenever the document changes: the scene graph and the entity
    /// tables. Used to show that playing left the document alone.
    pub fn document_hash(&self) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let text = format!("{:?}|{:?}", self.doc.graph, self.model.model);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Affine;
    use lamina_scene::{Action, BinOp, Expr, Node, ProtoVariable, VariableId};

    const OPTS: PlayOptionsDto = PlayOptionsDto { bezel: BezelDto::None, scale: ScaleModeDto::Fit, width: 200, height: 200 };

    /// Two 100 x 100 artboards, `A` with a button `btn` that navigates to `B`, plus the
    /// interaction. The window is 200 x 200, so the frame is drawn at scale 2.
    fn app_with_flow() -> (AppCore, NodeId, NodeId, NodeId) {
        let mut c = AppCore::new();
        let root = c.doc.graph.root();
        let a = c.doc.graph.get(root).unwrap().children[0];
        c.doc.graph.get_mut(a).unwrap().name = "A".into();
        if let NodeKind::Artboard { size } = &mut c.doc.graph.get_mut(a).unwrap().kind {
            *size = Size::new(100.0, 100.0);
        }
        let b = c.doc.graph.insert(root, 1, Node::artboard("B", Size::new(100.0, 100.0))).unwrap();
        c.doc.graph.get_mut(b).unwrap().transform = Affine::translate((500.0, 0.0));
        let mut btn = Node::new("btn", NodeKind::Frame { size: Size::new(40.0, 20.0), clip: false, constraints: None, layout: None });
        btn.transform = Affine::translate((10.0, 10.0));
        let btn = c.doc.graph.insert(a, 0, btn).unwrap();
        c.with_model(|m| m.add_interaction(btn, Trigger::Click, Action::NavigateTo(b)));
        (c, a, b, btn)
    }

    #[test]
    fn playing_runs_the_prototype_and_leaves_the_document_unchanged() {
        let (mut c, a, b, btn) = app_with_flow();
        let hash = c.document_hash();
        let (dirty, can_undo) = (c.is_dirty(), c.can_undo_any());
        let (model, builder) = c.play_snapshot();
        let mut s = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(a).unwrap() }, OPTS).unwrap();
        assert_eq!(s.runtime().state().current_frame, a);
        // The button covers frame x 10..50, y 10..30: window 20..100, 20..60 at scale 2.
        s.event(&PlayEventDto::PointerDown { x: 60.0, y: 40.0 }, 10.0);
        s.event(&PlayEventDto::PointerUp { x: 60.0, y: 40.0 }, 20.0);
        assert_eq!(s.runtime().state().current_frame, b, "a click on the button navigates");
        // A click outside the button does nothing in B.
        s.event(&PlayEventDto::PointerDown { x: 190.0, y: 190.0 }, 30.0);
        s.event(&PlayEventDto::PointerUp { x: 190.0, y: 190.0 }, 40.0);
        assert_eq!(s.runtime().state().current_frame, b);
        drop(s);
        assert_eq!(c.document_hash(), hash, "the document hash is the same after playing");
        assert_eq!((c.is_dirty(), c.can_undo_any()), (dirty, can_undo));
        assert!(c.document().graph.get(btn).is_some());
        // The original graph has no play clips: they live only in the snapshot.
        assert!(c.document().graph.iter().all(|n| n.name != stage::CLIP_NAME));
    }

    #[test]
    fn variables_update_and_conditions_are_evaluated_while_playing() {
        let (mut c, a, b, btn) = app_with_flow();
        let v = c.with_model(|m| {
            let v = VariableId(m.alloc_entity_id());
            m.variables.push(ProtoVariable { id: v, name: "taps".into(), initial: ProtoValue::Number(0.0) });
            v
        });
        c.with_model(|m| {
            m.interactions.clear();
            let inc = Expr::bin(BinOp::Add, Expr::Var(v), Expr::Lit(ProtoValue::Number(1.0)));
            let lt2 = Expr::bin(BinOp::Lt, Expr::Var(v), Expr::Lit(ProtoValue::Number(2.0)));
            let ge2 = Expr::bin(BinOp::Ge, Expr::Var(v), Expr::Lit(ProtoValue::Number(2.0)));
            let i1 = m.add_interaction(btn, Trigger::Click, Action::Back);
            let i2 = m.add_interaction(btn, Trigger::Click, Action::Back);
            for (id, cond, act) in [(i1, lt2, Action::SetVariable(v, inc)), (i2, ge2, Action::NavigateTo(b))] {
                let it = m.interactions.iter_mut().find(|i| i.id == id).unwrap();
                it.conditions = vec![cond];
                it.actions = vec![act];
            }
        });
        let (model, builder) = c.play_snapshot();
        let mut s = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(a).unwrap() }, OPTS).unwrap();
        let tap = |s: &mut PlaySession, t: f64| {
            s.event(&PlayEventDto::PointerDown { x: 60.0, y: 40.0 }, t);
            s.event(&PlayEventDto::PointerUp { x: 60.0, y: 40.0 }, t + 1.0);
        };
        tap(&mut s, 0.0);
        tap(&mut s, 10.0);
        assert_eq!(s.state_dto().unwrap().variables, vec![PlayVariableDto { name: "taps".into(), value: "2".into() }]);
        assert_eq!(s.runtime().state().current_frame, a);
        tap(&mut s, 20.0);
        assert_eq!(s.runtime().state().current_frame, b);
    }

    #[test]
    fn transitions_run_on_the_clock_and_block_input_until_done() {
        let (mut c, a, b, btn) = app_with_flow();
        c.with_model(|m| {
            let it = m.interactions.iter_mut().find(|i| i.source == btn).unwrap();
            it.transition = Transition::Dissolve { duration_ms: 200, easing: lamina_scene::Easing::Linear };
        });
        let (model, builder) = c.play_snapshot();
        let mut s = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(a).unwrap() }, OPTS).unwrap();
        s.event(&PlayEventDto::PointerDown { x: 60.0, y: 40.0 }, 1000.0);
        s.event(&PlayEventDto::PointerUp { x: 60.0, y: 40.0 }, 1001.0);
        assert!(s.is_transitioning());
        let layers = s.layers();
        assert_eq!(layers.iter().map(|l| l.frame).collect::<Vec<_>>(), vec![a, b]);
        s.tick(1100.0);
        let mid = s.layers();
        assert!((mid[0].alpha - 0.5).abs() < 0.02 && (mid[1].alpha - 0.5).abs() < 0.02, "{mid:?}");
        assert_eq!(s.target_at(60.0, 40.0).0, None, "input is ignored while a transition runs");
        s.tick(1300.0);
        assert!(!s.is_transitioning());
        assert_eq!(s.layers().len(), 1);
    }

    #[test]
    fn wheel_and_drag_scroll_a_container_and_fixed_layers_stay() {
        let mut c = AppCore::new();
        let root = c.doc.graph.root();
        let a = c.doc.graph.get(root).unwrap().children[0];
        if let NodeKind::Artboard { size } = &mut c.doc.graph.get_mut(a).unwrap().kind {
            *size = Size::new(100.0, 100.0);
        }
        let frame = |g: &mut lamina_scene::SceneGraph, parent: NodeId, y: f64, w: f64, h: f64| {
            let mut n = Node::new("f", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None });
            n.transform = Affine::translate((0.0, y));
            let at = g.get(parent).unwrap().children.len();
            g.insert(parent, at, n).unwrap()
        };
        let list = frame(&mut c.doc.graph, a, 0.0, 100.0, 100.0);
        c.doc.graph.get_mut(list).unwrap().layout_item.overflow = OverflowMode::ScrollY;
        let content = frame(&mut c.doc.graph, list, 0.0, 100.0, 300.0);
        let bar = frame(&mut c.doc.graph, a, 80.0, 100.0, 20.0);
        c.doc.graph.get_mut(bar).unwrap().layout_item.position = PositionMode::Fixed;
        let (model, builder) = c.play_snapshot();
        let mut s = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(a).unwrap() }, OPTS).unwrap();
        // Scale is 2: 40 window pixels of wheel are 20 frame units.
        s.event(&PlayEventDto::Wheel { x: 100.0, y: 50.0, dx: 0.0, dy: 40.0 }, 0.0);
        assert_eq!(s.scroll_offset(list), Vec2::new(0.0, 20.0));
        s.event(&PlayEventDto::Wheel { x: 100.0, y: 50.0, dx: 0.0, dy: 100000.0 }, 1.0);
        assert_eq!(s.scroll_offset(list), Vec2::new(0.0, 200.0), "clamped to the content");
        s.event(&PlayEventDto::Wheel { x: 100.0, y: 50.0, dx: 0.0, dy: -100000.0 }, 2.0);
        assert_eq!(s.scroll_offset(list).y, 0.0);
        // Dragging up by 60 window pixels scrolls down by 30 frame units.
        s.event(&PlayEventDto::PointerDown { x: 100.0, y: 100.0 }, 3.0);
        s.event(&PlayEventDto::PointerMove { x: 100.0, y: 40.0 }, 4.0);
        s.event(&PlayEventDto::PointerUp { x: 100.0, y: 40.0 }, 5.0);
        assert_eq!(s.scroll_offset(list).y, 30.0);
        // While scrolled, the content moved but the fixed bar did not.
        let layers = s.layers();
        let mut undo = Undo::default();
        s.stage(&layers, &mut undo);
        let rect = |g: &lamina_scene::SceneGraph, id| lamina_layout::connectors::node_world_rect(g, id).unwrap();
        assert_eq!((rect(s.graph(), content).y0, rect(s.graph(), bar).y0), (-30.0, 80.0));
        undo.restore(&mut s.model.graph);
        assert_eq!(rect(s.graph(), content).y0, 0.0);
    }

    #[test]
    fn overlays_are_modal_and_open_at_their_position() {
        let (mut c, a, b, btn) = app_with_flow();
        c.with_model(|m| {
            m.interactions.clear();
            let i = m.add_interaction(btn, Trigger::Click, Action::Back);
            m.interactions.iter_mut().find(|x| x.id == i).unwrap().actions = vec![Action::OpenOverlay(b, OverlayPosition::BottomRight)];
        });
        if let NodeKind::Artboard { size } = &mut c.doc.graph.get_mut(b).unwrap().kind {
            *size = Size::new(40.0, 30.0);
        }
        let (model, builder) = c.play_snapshot();
        let mut s = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(a).unwrap() }, OPTS).unwrap();
        s.event(&PlayEventDto::PointerDown { x: 60.0, y: 40.0 }, 0.0);
        s.event(&PlayEventDto::PointerUp { x: 60.0, y: 40.0 }, 1.0);
        let layers = s.layers();
        assert_eq!(layers.len(), 2);
        assert_eq!((layers[1].dx, layers[1].dy, layers[1].scrim > 0.0), (60.0, 70.0, true));
        // The button of the frame below no longer answers.
        assert_eq!(s.target_at(60.0, 40.0).0, None);
        assert_eq!(s.target_at(190.0, 190.0).0, Some(b));
    }

    #[test]
    fn bad_starts_and_options_are_reported() {
        let (mut c, a, _, _) = app_with_flow();
        let group = c.doc.graph.insert(a, 1, Node::group("g")).unwrap();
        let (model, builder) = c.play_snapshot();
        let err = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(group).unwrap() }, OPTS).err().unwrap();
        assert!(err.message.contains("not a frame"), "{}", err.message);
        let (model, builder) = c.play_snapshot();
        assert!(PlaySession::start(model, builder, PlayStartDto::Flow { id: 77 }, OPTS).is_err());
        let (model, builder) = c.play_snapshot();
        let tiny = PlayOptionsDto { width: 1, height: 9_999_999, ..OPTS };
        let mut s = PlaySession::start(model, builder, PlayStartDto::Frame { id: node_id_out(a).unwrap() }, tiny).unwrap();
        assert_eq!((s.window.width, s.window.height), (64.0, 2048.0));
        s.set_options(OPTS);
        assert!(s.take_dirty());
    }

    #[test]
    fn targets_list_flows_and_frames_and_behavior_edits_undo() {
        let (mut c, a, b, btn) = app_with_flow();
        c.with_model(|m| {
            let id = FlowId(m.alloc_entity_id());
            m.flows.push(lamina_scene::Flow { id, name: "Main".into(), start: Some(a) });
        });
        let t = c.play_targets().unwrap();
        assert_eq!((t.flows.len(), t.flows[0].start_name.as_deref()), (1, Some("A")));
        let names: Vec<_> = t.frames.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["A", "btn", "B"]);
        let id = node_id_out(btn).unwrap();
        let beh = PlayBehaviorDto { overflow: OverflowDto::ScrollBoth, position: PositionDto::Sticky, inset: Some(AbsolutePinDto { left: None, right: None, top: Some(4.0), bottom: None }) };
        c.play_behavior_set(id, beh).unwrap();
        assert_eq!(c.play_behavior_get(id).unwrap(), beh);
        assert!(c.is_dirty());
        c.undo().unwrap();
        assert_eq!(c.play_behavior_get(id).unwrap().position, PositionDto::Static);
        assert!(c.play_behavior_get(node_id_out(b).unwrap()).is_ok());
        assert!(c.play_behavior_get(9999).is_err());
    }

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    /// Needs an adapter; skips on machines without one.
    #[test]
    fn a_frame_renders_to_the_play_canvas_size() {
        let _gpu = crate::gpu_guard::lock();
        if OffscreenRenderer::try_new().is_none() {
            eprintln!("SKIPPED: no wgpu adapter available on this machine");
            return;
        }
        use lamina_scene::lamina_geom::{Anchor, SubPath};
        let (mut c, a, _, _) = app_with_flow();
        // A red square at frame (10, 10) to (50, 30).
        let pts = [(10.0, 10.0), (50.0, 10.0), (50.0, 30.0), (10.0, 30.0)];
        let sp = SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true);
        let mut square = Node::vector_path("square", vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut square.kind {
            *fill = Some(lamina_scene::Fill { color: Rgba::new(1.0, 0.0, 0.0, 1.0), rule: lamina_scene::FillRule::NonZero });
        }
        c.doc.graph.insert(a, 0, square).unwrap();
        let (model, builder) = c.play_snapshot();
        let start = PlayStartDto::Frame { id: node_id_out(a).unwrap() };
        let mut s = PlaySession::start(model, builder, start, OPTS).unwrap();
        let f = s.render().unwrap();
        assert_eq!((f.width, f.height), (200, 200));
        assert_eq!(f.rgba.len(), (200usize * 200 * 4).div_ceil(3) * 4);
        let px = |f: &PlayFrameDto, x: usize, y: usize| {
            let at = (y * 200 + x) * 4;
            // Each 4 pixels bytes are 16 bytes = 22 base64 characters; decode the few needed.
            let chars: Vec<u8> = f.rgba.bytes().skip(at / 3 * 4).take(8).collect();
            let val = |c: u8| B64.iter().position(|b| *b == c).unwrap_or(0) as u32;
            let mut bytes = Vec::new();
            for q in chars.chunks(4) {
                let n = (val(q[0]) << 18) | (val(q[1]) << 12) | (val(q[2]) << 6) | val(q[3]);
                bytes.extend([(n >> 16) as u8, (n >> 8) as u8, n as u8]);
            }
            let o = at % 3;
            [bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]
        };
        // Scale 2: the square covers window (20, 20) to (100, 60) on the white frame.
        assert_eq!(px(&f, 60, 40), [255, 0, 0, 255]);
        assert_eq!(px(&f, 150, 150), [255, 255, 255, 255]);
        // With a phone bezel the corner of the window is the dark backdrop, not the frame.
        s.set_options(PlayOptionsDto { bezel: BezelDto::Phone, ..OPTS });
        let phone = s.render().unwrap();
        assert!(px(&phone, 2, 2)[0] < 40);
    }
}
