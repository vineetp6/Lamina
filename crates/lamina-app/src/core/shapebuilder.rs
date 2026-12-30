//! Boolean and Shape Builder bridge (Req 10, 11). Each applied edit is one history step.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::boolean::{ApplyBoolean, BooleanMode};
use lamina_editor::{ShapeBuilderOutcome, ShapeBuilderTool};
use lamina_scene::kurbo::BezPath;
use lamina_scene::lamina_geom::boolean::BoolOp;
use lamina_scene::lamina_geom::to_bez_path;
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, InputEventDto, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BooleanOpDto {
    Union,
    Subtract,
    Intersect,
    Exclude,
    Divide,
}

impl From<BooleanOpDto> for BoolOp {
    fn from(o: BooleanOpDto) -> Self {
        match o {
            BooleanOpDto::Union => Self::Union,
            BooleanOpDto::Subtract => Self::Subtract,
            BooleanOpDto::Intersect => Self::Intersect,
            BooleanOpDto::Exclude => Self::Exclude,
            BooleanOpDto::Divide => Self::Divide,
        }
    }
}

/// Shape Builder state for the overlay.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ShapeBuilderStateDto {
    /// A shape set is loaded.
    pub active: bool,
    /// The drag in progress removes faces (Alt held at press).
    pub removing: bool,
    /// SVG path data (world units) of each highlighted face.
    pub highlight: Vec<String>,
    /// The last event applied a command and ended the session.
    pub applied: bool,
}

#[derive(Default)]
pub(crate) struct ShapeBuilderState {
    pub(super) tool: ShapeBuilderTool,
}

impl AppCore {
    /// Applies a Boolean to `ids`. Non-destructive keeps the sources and adds a live result.
    pub fn apply_boolean(&mut self, op: BooleanOpDto, ids: &[NodeIdDto], non_destructive: bool) -> Result<()> {
        let mode = if non_destructive { BooleanMode::NonDestructive } else { BooleanMode::Destructive };
        let sources = ids.iter().copied().map(node_id_in).collect();
        self.run_edit(Box::new(ApplyBoolean::new(op.into(), sources, mode)))
    }

    fn shape_builder_state(&self) -> ShapeBuilderStateDto {
        let tool = &self.shape_builder.tool;
        let highlight = tool
            .highlight_outlines()
            .into_iter()
            .map(|face| {
                let mut path = BezPath::new();
                for sp in face.iter().filter(|s| !s.anchors.is_empty()) {
                    path.extend(to_bez_path(sp).elements().iter().copied());
                }
                path.to_svg()
            })
            .collect();
        ShapeBuilderStateDto { active: tool.is_active(), removing: tool.is_removing(), highlight, applied: false }
    }

    /// Loads the selected shapes into the Shape Builder.
    pub fn shape_builder_begin(&mut self) -> Result<ShapeBuilderStateDto> {
        let sources = self.current_selection();
        self.shape_builder.tool.begin(&self.doc, &sources)?;
        Ok(self.shape_builder_state())
    }

    /// Feeds one pointer or key event (screen coordinates) to the Shape Builder. Releasing the
    /// pointer applies the merge or removal as one command.
    pub fn shape_builder_event(&mut self, event: &InputEventDto) -> Result<ShapeBuilderStateDto> {
        let Some(ev) = event.to_editor(|p| self.viewport.to_world(p)) else {
            return Ok(self.shape_builder_state());
        };
        let before = self.marker();
        let outcome = self.shape_builder.tool.handle(&ev, &mut self.doc);
        let applied = outcome == ShapeBuilderOutcome::Applied;
        if applied {
            self.after_edit(before);
        }
        Ok(ShapeBuilderStateDto { applied, ..self.shape_builder_state() })
    }

    /// Leaves the Shape Builder without changing the document.
    pub fn shape_builder_end(&mut self) {
        self.shape_builder.tool.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{node_id_out, ModifiersDto};
        use lamina_scene::kurbo::Rect;
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::{Node, NodeKind};

    fn core() -> (AppCore, NodeIdDto, NodeIdDto) {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut ids = Vec::new();
        for (i, r) in [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(5.0, 5.0, 15.0, 15.0)].into_iter().enumerate() {
            let n = Node::new("S", NodeKind::VectorPath { subpaths: vec![primitives::rectangle(r)], fill: None, stroke: None });
            let id = c.doc.graph.insert(board, i, n).unwrap();
            ids.push(node_id_out(id).unwrap());
        }
        (c, ids[0], ids[1])
    }

    fn ev(kind: u8, x: f64, y: f64) -> InputEventDto {
        let mods = ModifiersDto { shift: false, alt: false, ctrl: false };
        match kind {
            0 => InputEventDto::Down { x, y, mods },
            1 => InputEventDto::Move { x, y, mods },
            _ => InputEventDto::Up { x, y, mods },
        }
    }

    #[test]
    fn boolean_is_one_undoable_step_and_needs_two_sources() {
        let (mut c, a, b) = core();
        let steps = c.doc.history.done().len();
        c.apply_boolean(BooleanOpDto::Union, &[a, b], false).unwrap();
        assert_eq!(c.doc.history.done().len(), steps + 1);
        c.undo().unwrap();
        c.apply_boolean(BooleanOpDto::Exclude, &[a, b], true).unwrap();
        assert!(c.apply_boolean(BooleanOpDto::Union, &[a], false).is_err());
    }

    #[test]
    fn shape_builder_drag_highlights_then_one_command_on_release() {
        let (mut c, a, b) = core();
        c.select_nodes(&[a, b]).unwrap();
        assert!(c.shape_builder_begin().unwrap().active);
        let to_screen = |x: f64, y: f64| {
            let p = c.viewport.to_screen(lamina_scene::kurbo::Point::new(x, y));
            (p.x, p.y)
        };
        let (x0, y0) = to_screen(2.0, 2.0);
        let (x1, y1) = to_screen(7.0, 7.0);
        c.shape_builder_event(&ev(0, x0, y0)).unwrap();
        let mid = c.shape_builder_event(&ev(1, x1, y1)).unwrap();
        assert_eq!(mid.highlight.len(), 2);
        let steps = c.doc.history.done().len();
        let end = c.shape_builder_event(&ev(2, x1, y1)).unwrap();
        assert!(end.applied && !end.active);
        assert_eq!(c.doc.history.done().len(), steps + 1);
        assert!(c.shape_builder_begin().is_err());
    }
}
