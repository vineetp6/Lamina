//! Shape Builder tool (Req 11). Drag across the faces of the overlay of the selected shapes to
//! merge them. Hold Alt to remove the faces instead. The faces under the pointer are highlighted
//! while dragging, and releasing applies one [`ApplyShapeBuilder`] command.

use kurbo::{Affine, Point};
use lamina_doc::boolean::source_operands;
use lamina_doc::shape_builder::ApplyShapeBuilder;
use lamina_doc::Document;
use lamina_geom::arrangement::Arrangement;
use lamina_geom::boolean::FillRule;
use lamina_geom::SubPath;
use lamina_scene::NodeId;

use crate::input::InputEvent;
use crate::input::Key;

/// What a handled event did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeBuilderOutcome {
    /// Nothing changed.
    Idle,
    /// The highlighted face set changed or is still being dragged.
    Dragging,
    /// The gesture ended without a change to the document.
    Cancelled,
    /// One command was applied. The sources were replaced.
    Applied,
}

#[derive(Clone, Debug)]
struct Drag {
    remove: bool,
    faces: Vec<usize>,
}

/// The Shape Builder state machine.
#[derive(Debug, Default)]
pub struct ShapeBuilderTool {
    sources: Vec<NodeId>,
    arrangement: Option<Arrangement>,
    parent_world: Affine,
    drag: Option<Drag>,
}

impl ShapeBuilderTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the overlay of `sources` (at least two vector paths with one parent).
    pub fn begin(&mut self, doc: &Document, sources: &[NodeId]) -> Result<(), lamina_doc::CommandError> {
        self.end();
        if sources.len() < 2 {
            return Err(lamina_doc::CommandError::Invalid("the shape builder needs at least two shapes".into()));
        }
        let (parent, ops) = source_operands(&doc.graph, sources)?;
        self.parent_world = doc.graph.world_transform(parent);
        self.arrangement = Some(Arrangement::new(&ops, FillRule::NonZero));
        self.sources = sources.to_vec();
        Ok(())
    }

    /// Drops the loaded shapes and any drag.
    pub fn end(&mut self) {
        self.sources.clear();
        self.arrangement = None;
        self.drag = None;
    }

    pub fn is_active(&self) -> bool {
        self.arrangement.is_some()
    }

    pub fn sources(&self) -> &[NodeId] {
        &self.sources
    }

    /// True while an Alt drag is removing faces.
    pub fn is_removing(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.remove)
    }

    /// Indices of the faces collected by the drag in progress.
    pub fn highlighted(&self) -> &[usize] {
        self.drag.as_ref().map_or(&[], |d| d.faces.as_slice())
    }

    /// Outlines of the highlighted faces in world space, one entry per face.
    pub fn highlight_outlines(&self) -> Vec<Vec<SubPath>> {
        let Some(arr) = &self.arrangement else { return Vec::new() };
        self.highlighted()
            .iter()
            .filter_map(|i| arr.face(*i))
            .map(|f| f.iter().map(|s| transform(self.parent_world, s)).collect())
            .collect()
    }

    /// Number of faces in the overlay.
    pub fn face_count(&self) -> usize {
        self.arrangement.as_ref().map_or(0, Arrangement::face_count)
    }

    fn collect(&mut self, world: Point) -> bool {
        let (Some(arr), Some(drag)) = (&self.arrangement, &mut self.drag) else { return false };
        let p = self.parent_world.inverse() * world;
        match arr.face_at(p) {
            Some(i) if !drag.faces.contains(&i) => {
                drag.faces.push(i);
                true
            }
            _ => false,
        }
    }

    /// Handles one event; positions are in world space.
    pub fn handle(&mut self, ev: &InputEvent, doc: &mut Document) -> ShapeBuilderOutcome {
        if self.arrangement.is_none() {
            return ShapeBuilderOutcome::Idle;
        }
        match ev {
            InputEvent::Down { pos, mods } => {
                self.drag = Some(Drag { remove: mods.alt, faces: Vec::new() });
                self.collect(*pos);
                ShapeBuilderOutcome::Dragging
            }
            InputEvent::Move { pos, .. } if self.drag.is_some() => {
                self.collect(*pos);
                ShapeBuilderOutcome::Dragging
            }
            InputEvent::Up { pos, .. } if self.drag.is_some() => {
                self.collect(*pos);
                self.finish(doc)
            }
            InputEvent::Key { key: Key::Escape, .. } if self.drag.is_some() => {
                self.drag = None;
                ShapeBuilderOutcome::Cancelled
            }
            _ => ShapeBuilderOutcome::Idle,
        }
    }

    fn finish(&mut self, doc: &mut Document) -> ShapeBuilderOutcome {
        let Some(drag) = self.drag.take() else { return ShapeBuilderOutcome::Idle };
        let (merge, remove) = if drag.remove { (Vec::new(), drag.faces) } else { (drag.faces, Vec::new()) };
        if merge.len() < 2 && remove.is_empty() {
            return ShapeBuilderOutcome::Cancelled;
        }
        match doc.execute(Box::new(ApplyShapeBuilder::new(self.sources.clone(), merge, remove))) {
            Ok(()) => {
                self.end();
                ShapeBuilderOutcome::Applied
            }
            Err(_) => ShapeBuilderOutcome::Cancelled,
        }
    }
}

fn transform(a: Affine, sp: &SubPath) -> SubPath {
    let anchors = sp
        .anchors
        .iter()
        .map(|an| {
            let p = a * an.pos;
            lamina_geom::Anchor {
                pos: p,
                mode: an.mode,
                handle_in: a * (an.pos + an.handle_in) - p,
                handle_out: a * (an.pos + an.handle_out) - p,
            }
        })
        .collect();
    SubPath::new(anchors, sp.closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Modifiers;
    use kurbo::{Rect, Size};
    use lamina_geom::primitives;
    use lamina_scene::{Node, NodeKind};

    fn setup() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let mk = |r: Rect| {
            Node::new("S", NodeKind::VectorPath { subpaths: vec![primitives::rectangle(r)], fill: None, stroke: None })
        };
        let a = d.graph.insert(board, 0, mk(Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let b = d.graph.insert(board, 1, mk(Rect::new(5.0, 5.0, 15.0, 15.0))).unwrap();
        (d, board, a, b)
    }

    fn at(x: f64, y: f64, mods: Modifiers) -> (InputEvent, InputEvent, InputEvent) {
        let pos = Point::new(x, y);
        (InputEvent::Down { pos, mods }, InputEvent::Move { pos, mods }, InputEvent::Up { pos, mods })
    }

    #[test]
    fn drag_highlights_faces_and_release_merges_as_one_command() {
        let (mut d, board, a, b) = setup();
        let mut t = ShapeBuilderTool::new();
        t.begin(&d, &[a, b]).unwrap();
        assert_eq!(t.face_count(), 3);
        let m = Modifiers::NONE;
        assert_eq!(t.handle(&at(2.0, 2.0, m).0, &mut d), ShapeBuilderOutcome::Dragging);
        assert_eq!(t.highlighted().len(), 1);
        t.handle(&at(7.0, 7.0, m).1, &mut d);
        t.handle(&at(7.5, 7.5, m).1, &mut d);
        assert_eq!(t.highlighted().len(), 2);
        assert_eq!(t.highlight_outlines().len(), 2);
        assert_eq!(t.handle(&at(7.0, 7.0, m).2, &mut d), ShapeBuilderOutcome::Applied);
        assert_eq!(d.history.done().len(), 1);
        assert_eq!(d.graph.get(board).unwrap().children.len(), 2);
        assert!(!t.is_active());
    }

    #[test]
    fn alt_drag_removes_and_a_single_face_merge_does_nothing() {
        let (mut d, board, a, b) = setup();
        let mut t = ShapeBuilderTool::new();
        t.begin(&d, &[a, b]).unwrap();
        let m = Modifiers::NONE;
        t.handle(&at(2.0, 2.0, m).0, &mut d);
        assert_eq!(t.handle(&at(2.0, 2.0, m).2, &mut d), ShapeBuilderOutcome::Cancelled);
        assert!(!d.history.can_undo());
        t.handle(&at(7.0, 7.0, Modifiers::ALT).0, &mut d);
        assert!(t.is_removing());
        assert_eq!(t.handle(&at(7.0, 7.0, Modifiers::ALT).2, &mut d), ShapeBuilderOutcome::Applied);
        assert_eq!(d.graph.get(board).unwrap().children.len(), 2);
        assert_eq!(d.history.done().len(), 1);
    }

    #[test]
    fn begin_needs_two_shapes_and_escape_cancels() {
        let (mut d, _, a, b) = setup();
        let mut t = ShapeBuilderTool::new();
        assert!(t.begin(&d, &[a]).is_err());
        t.begin(&d, &[a, b]).unwrap();
        t.handle(&at(2.0, 2.0, Modifiers::NONE).0, &mut d);
        let esc = InputEvent::Key { key: Key::Escape, mods: Modifiers::NONE };
        assert_eq!(t.handle(&esc, &mut d), ShapeBuilderOutcome::Cancelled);
        assert!(t.highlighted().is_empty());
    }
}
