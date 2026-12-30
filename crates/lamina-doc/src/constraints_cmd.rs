//! Pin constraint and breakpoint edits (Req 42): `ResizeFrame`, `SetPins` and `SetBreakpoints`.
//!
//! `ResizeFrame` resizes a frame and applies the pins to its descendants in one command.
//! Undo restores the exact transforms and sizes it replaced.

use lamina_layout::{preview_resize, ResizeError};
use lamina_scene::kurbo::{Affine, Size};
use lamina_scene::{Breakpoint, Breakpoints, DocumentModel, NodeId, NodeKind, Pin, SceneGraph};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::model_edit::ModelCommand;
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_RESIZE_FRAME: u16 = 720;
pub const KIND_SET_PINS: u16 = 721;

fn not_applied<T>() -> Result<T> {
    Err(CommandError::Invalid("command has not been applied".into()))
}

fn from_resize(e: ResizeError) -> CommandError {
    match e {
        ResizeError::MissingNode(id) => CommandError::MissingNode(id),
        other => CommandError::Invalid(other.to_string()),
    }
}

/// State of one node before a resize.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Saved {
    id: NodeId,
    transform: Affine,
    size: Option<Size>,
}

fn set_frame_size(g: &mut SceneGraph, id: NodeId, new: Size) {
    if let Some(NodeKind::Frame { size, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
        *size = new;
    }
}

/// Resizes a frame and applies the pins of its descendants (non-auto-layout frames only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResizeFrame {
    pub id: NodeId,
    pub size: Size,
    old: Option<Vec<Saved>>,
}

impl ResizeFrame {
    pub fn new(id: NodeId, size: Size) -> Self {
        Self { id, size, old: None }
    }

    /// Resizes `id` to the width of `bp`, keeping its height. `None` when `id` is not a frame.
    pub fn to_breakpoint(g: &SceneGraph, id: NodeId, bp: &Breakpoint) -> Option<Self> {
        match g.get(id).map(|n| &n.kind) {
            Some(NodeKind::Frame { size, .. }) => Some(Self::new(id, Size::new(bp.width, size.height))),
            _ => None,
        }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for ResizeFrame {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let plan = preview_resize(g, self.id, self.size).map_err(from_resize)?;
        let mut old = Vec::with_capacity(plan.len());
        for geom in &plan {
            let n = g.get_mut(geom.id).ok_or(CommandError::MissingNode(geom.id))?;
            let size = match &n.kind {
                NodeKind::Frame { size, .. } => Some(*size),
                _ => None,
            };
            old.push(Saved { id: geom.id, transform: n.transform, size });
            n.transform = geom.transform;
            if let Some(s) = geom.size {
                set_frame_size(g, geom.id, s);
            }
        }
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some(old) = self.old.take() else { return not_applied() };
        for s in old.iter().rev() {
            let n = g.get_mut(s.id).ok_or(CommandError::MissingNode(s.id))?;
            n.transform = s.transform;
            if let Some(size) = s.size {
                set_frame_size(g, s.id, size);
            }
        }
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_RESIZE_FRAME, self)
    }
}

/// Sets (or with `None` clears) the pins of a node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetPins {
    pub id: NodeId,
    pub pin: Option<Pin>,
    old: Option<Option<Pin>>,
}

impl SetPins {
    pub fn new(id: NodeId, pin: Option<Pin>) -> Self {
        Self { id, pin, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetPins {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let n = g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?;
        self.old = Some(std::mem::replace(&mut n.layout_item.pin, self.pin));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some(old) = self.old else { return not_applied() };
        g.get_mut(self.id).ok_or(CommandError::MissingNode(self.id))?.layout_item.pin = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_PINS, self)
    }
}

/// Replaces the document's breakpoints. Names must be unique and non-empty, widths positive
/// and finite.
#[derive(Clone, Debug, PartialEq)]
pub struct SetBreakpoints {
    pub breakpoints: Breakpoints,
    old: Option<Breakpoints>,
}

impl SetBreakpoints {
    pub fn new(breakpoints: Breakpoints) -> Self {
        Self { breakpoints, old: None }
    }
}

impl ModelCommand for SetBreakpoints {
    fn apply(&mut self, m: &mut DocumentModel) -> Result<()> {
        let list = &self.breakpoints.list;
        let widths_ok = list.iter().all(|b| b.width.is_finite() && b.width > 0.0);
        let names_ok = list.iter().enumerate().all(|(i, b)| !b.name.is_empty() && list[..i].iter().all(|p| p.name != b.name));
        if !widths_ok || !names_ok {
            return Err(CommandError::Invalid("breakpoints need unique names and positive finite widths".into()));
        }
        self.old = Some(std::mem::replace(&mut m.breakpoints, self.breakpoints.clone()));
        Ok(())
    }

    fn revert(&mut self, m: &mut DocumentModel) -> Result<()> {
        let Some(old) = self.old.take() else { return not_applied() };
        m.breakpoints = old;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Rect;
    use lamina_scene::{Node, PinMode};

    fn frame(g: &mut SceneGraph, parent: NodeId, w: f64, h: f64, x: f64, pin: Option<Pin>) -> NodeId {
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((x, 0.0));
        n.layout_item.pin = pin;
        let idx = g.get(parent).map_or(0, |p| p.children.len());
        g.insert(parent, idx, n).expect("insert")
    }

    fn setup() -> (SceneGraph, NodeId, NodeId, NodeId) {
        let mut g = SceneGraph::new();
        let ab = g.insert(g.root(), 0, Node::artboard("a", Size::new(2000.0, 2000.0))).expect("artboard");
        let p = frame(&mut g, ab, 100.0, 100.0, 0.0, None);
        let pin = Some(Pin { horizontal: PinMode::End, vertical: PinMode::Start });
        let c = frame(&mut g, p, 20.0, 20.0, 10.0, pin);
        let shape = g.insert(p, 1, Node::group("g")).expect("group");
        g.get_mut(shape).expect("g").layout_item.pin = Some(Pin { horizontal: PinMode::Scale, vertical: PinMode::Scale });
        g.insert(
            shape,
            0,
            Node::vector_path(
                "r",
                vec![lamina_scene::lamina_geom::primitives::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0))],
            ),
        )
        .expect("path");
        (g, p, c, shape)
    }

    #[test]
    fn resize_applies_pins_and_undo_restores_exactly() {
        let (mut g, p, c, shape) = setup();
        let before = g.clone();
        let mut cmd = ResizeFrame::new(p, Size::new(300.0, 100.0));
        cmd.apply(&mut g).expect("apply");
        assert!(matches!(g.get(p).map(|n| &n.kind), Some(NodeKind::Frame { size, .. }) if *size == Size::new(300.0, 100.0)));
        assert_eq!(g.get(c).expect("c").transform.translation().x, 210.0);
        assert_ne!(g.get(shape).expect("g").transform, before.get(shape).expect("g").transform);
        cmd.revert(&mut g).expect("revert");
        assert_eq!(g, before);
        cmd.apply(&mut g).expect("redo");
        assert_eq!(g.get(c).expect("c").transform.translation().x, 210.0);
    }

    #[test]
    fn record_round_trips_and_errors_leave_graph_unchanged() {
        let (mut g, p, _, _) = setup();
        let cmd = ResizeFrame::new(p, Size::new(10.0, 10.0));
        let back = ResizeFrame::from_record(&Command::serialize(&cmd)).expect("decode");
        assert_eq!(back, cmd);
        let before = g.clone();
        assert!(ResizeFrame::new(p, Size::new(-1.0, 5.0)).apply(&mut g).is_err());
        assert!(ResizeFrame::new(g.root(), Size::new(5.0, 5.0)).apply(&mut g).is_err());
        assert_eq!(g, before);
    }

    #[test]
    fn set_pins_undo() {
        let (mut g, p, c, _) = setup();
        let old = g.get(c).expect("c").layout_item.pin;
        let mut cmd = SetPins::new(c, Some(Pin { horizontal: PinMode::Center, vertical: PinMode::Stretch }));
        cmd.apply(&mut g).expect("apply");
        assert_eq!(g.get(c).expect("c").layout_item.pin.map(|p| p.horizontal), Some(PinMode::Center));
        cmd.revert(&mut g).expect("revert");
        assert_eq!(g.get(c).expect("c").layout_item.pin, old);
        assert!(SetPins::new(p, None).revert(&mut g).is_err());
    }

    #[test]
    fn set_breakpoints_validates_and_undoes() {
        let mut m = DocumentModel::new();
        assert_eq!(m.breakpoints.list.iter().map(|b| b.width).collect::<Vec<_>>(), [360.0, 390.0, 768.0, 1280.0, 1440.0]);
        let custom = Breakpoints { list: vec![Breakpoint { name: "Watch".into(), width: 200.0 }] };
        let mut cmd = SetBreakpoints::new(custom.clone());
        cmd.apply(&mut m).expect("apply");
        assert_eq!(m.breakpoints, custom);
        cmd.revert(&mut m).expect("revert");
        assert_eq!(m.breakpoints, Breakpoints::default());
        let dup = Breakpoints { list: vec![Breakpoint { name: "A".into(), width: 1.0 }, Breakpoint { name: "A".into(), width: 2.0 }] };
        assert!(SetBreakpoints::new(dup).apply(&mut m).is_err());
        assert_eq!(m.breakpoints, Breakpoints::default());
    }
}
