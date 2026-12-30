//! Pin constraints and breakpoints bridge (Req 42): pins, the breakpoint list, and live frame
//! resizing. A live resize is only previewed (nothing is written to the document) until the user
//! commits it as one undoable step.

use lamina_doc::{ResizeFrame, SetBreakpoints, SetPins};
use lamina_layout::preview_resize;
use lamina_scene::kurbo::Size;
use lamina_scene::{Breakpoint, Breakpoints, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::autolayout::{pin_in, PinModesDto};
use super::AppCore;
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BreakpointDto {
    pub name: String,
    pub width: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FrameSizeDto {
    pub width: f64,
    pub height: f64,
}

/// What a live resize changes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ResizePreviewDto {
    pub width: f64,
    pub height: f64,
    /// Nodes the pins move or resize, the frame itself not counted.
    pub changed: u32,
}

fn finite_size(width: f64, height: f64) -> Result<Size> {
    if width.is_finite() && height.is_finite() && width >= 0.0 && height >= 0.0 {
        Ok(Size::new(width, height))
    } else {
        Err(BridgeError::invalid("the size must be finite and not negative"))
    }
}

impl AppCore {
    /// The document's breakpoints in display order. The defaults are 360, 390, 768, 1280 and 1440 px.
    pub fn breakpoints_list(&self) -> Vec<BreakpointDto> {
        self.model.model.breakpoints.list.iter().map(|b| BreakpointDto { name: b.name.clone(), width: b.width }).collect()
    }

    /// Replaces the breakpoints. Names must be unique and widths positive.
    pub fn breakpoints_set(&mut self, list: Vec<BreakpointDto>) -> Result<()> {
        let list = list.into_iter().map(|b| Breakpoint { name: b.name, width: b.width }).collect();
        self.run_model_cmd(Box::new(SetBreakpoints::new(Breakpoints { list })))
    }

    /// Sets the pins of a node, or clears them with `None`.
    pub fn pins_set(&mut self, id: NodeIdDto, pin: Option<PinModesDto>) -> Result<()> {
        let nid = self.ux_node(id)?;
        self.run_edit(Box::new(SetPins::new(nid, pin.map(pin_in))))
    }

    /// The size of a frame.
    pub fn frame_size_get(&self, id: NodeIdDto) -> Result<FrameSizeDto> {
        let nid = self.ux_node(id)?;
        match self.doc.graph.get(nid).map(|n| &n.kind) {
            Some(NodeKind::Frame { size, .. }) => Ok(FrameSizeDto { width: size.width, height: size.height }),
            _ => Err(BridgeError::invalid("the node is not a frame")),
        }
    }

    /// Shows the frame at a new size with its pins applied, without changing the document.
    pub fn frame_resize_preview(&mut self, id: NodeIdDto, width: f64, height: f64) -> Result<ResizePreviewDto> {
        let nid = self.ux_node(id)?;
        let size = finite_size(width, height)?;
        let plan = preview_resize(&self.doc.graph, nid, size).map_err(|e| BridgeError::invalid(e.to_string()))?;
        let changed = u32::try_from(plan.len().saturating_sub(1)).unwrap_or(u32::MAX);
        self.ux.resize_preview = Some(plan);
        Ok(ResizePreviewDto { width, height, changed })
    }

    /// Drops a live resize preview.
    pub fn frame_resize_cancel(&mut self) {
        self.ux.resize_preview = None;
    }

    /// Resizes the frame for real as one undoable step.
    pub fn frame_resize_commit(&mut self, id: NodeIdDto, width: f64, height: f64) -> Result<()> {
        self.ux.resize_preview = None;
        let nid = self.ux_node(id)?;
        let size = finite_size(width, height)?;
        self.run_edit(Box::new(ResizeFrame::new(nid, size)))
    }

    /// Resizes the frame to the width of a breakpoint, keeping its height.
    pub fn breakpoint_resize_to(&mut self, id: NodeIdDto, name: &str) -> Result<()> {
        self.ux.resize_preview = None;
        let nid = self.ux_node(id)?;
        let bp = self
            .model
            .model
            .breakpoints
            .get(name)
            .cloned()
            .ok_or_else(|| BridgeError::invalid(format!("there is no breakpoint named {name}")))?;
        let cmd = ResizeFrame::to_breakpoint(&self.doc.graph, nid, &bp).ok_or_else(|| BridgeError::invalid("the node is not a frame"))?;
        self.run_edit(Box::new(cmd))
    }
}

#[cfg(test)]
mod tests {
    use super::super::autolayout::PinModeDto;
    use super::*;
    use crate::dto::node_id_in;

    #[test]
    fn breakpoints_default_edit_and_validate() {
        let mut c = AppCore::new();
        let widths: Vec<f64> = c.breakpoints_list().iter().map(|b| b.width).collect();
        assert_eq!(widths, vec![360.0, 390.0, 768.0, 1280.0, 1440.0]);
        let dup = vec![BreakpointDto { name: "A".into(), width: 100.0 }, BreakpointDto { name: "A".into(), width: 200.0 }];
        assert!(c.breakpoints_set(dup).is_err());
        c.breakpoints_set(vec![BreakpointDto { name: "Narrow".into(), width: 320.0 }]).unwrap();
        assert_eq!(c.breakpoints_list().len(), 1);
        c.undo().unwrap();
        assert_eq!(c.breakpoints_list().len(), 5);
    }

    #[test]
    fn live_resize_previews_without_writing_then_commits_with_pins() {
        let mut c = AppCore::new();
        let ab = c.ux_first_artboard();
        let frame = c.ux_new_frame(ab, 100.0, 100.0);
        let child = c.ux_new_frame(node_id_in(frame), 20.0, 20.0);
        c.pins_set(child, Some(PinModesDto { horizontal: PinModeDto::End, vertical: PinModeDto::Start })).unwrap();

        let before = c.document().graph.clone();
        let p = c.frame_resize_preview(frame, 300.0, 100.0).unwrap();
        assert_eq!(p.changed, 1);
        assert_eq!(c.document().graph, before, "a preview does not touch the document");
        assert_eq!(c.frame_size_get(frame).unwrap().width, 100.0);
        assert!(c.frame_resize_preview(frame, f64::NAN, 1.0).is_err());

        c.frame_resize_commit(frame, 300.0, 100.0).unwrap();
        assert!(c.ux.resize_preview.is_none());
        assert_eq!(c.frame_size_get(frame).unwrap().width, 300.0);
        c.undo().unwrap();
        assert_eq!(c.frame_size_get(frame).unwrap().width, 100.0);

        c.breakpoint_resize_to(frame, "Phone").unwrap();
        assert_eq!(c.frame_size_get(frame).unwrap().width, 390.0);
        assert!(c.breakpoint_resize_to(frame, "Nope").is_err());
        assert!(c.breakpoint_resize_to(crate::dto::node_id_out(ab).unwrap(), "Phone").is_err(), "an artboard is not a frame");
    }
}
