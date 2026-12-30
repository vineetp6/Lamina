//! Smart guides, guide-aware snapping and Alt measurements for the bridge (Req 3, 34.4).
//!
//! [`SmartState`] keeps the guides the UI created and the [`Snapper`] that uses them. The
//! Select tool receives a [`SmartSnapContext`] built here each time a gesture starts.

use lamina_editor::smart_guides::{measure, snap_candidates};
use lamina_editor::{Guide, Measurement, SelectTool, SmartGuideSet, SmartSnapContext, Snapper};
use lamina_scene::kurbo::Rect;
use lamina_scene::{NodeId, SceneGraph};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::dto::AxisDto;

/// A ruler guide. A `Vertical` guide is the line `x = position`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct GuideDto {
    pub axis: AxisDto,
    pub position: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SmartGuideDto {
    pub vertical: bool,
    pub position: f64,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SegmentDto {
    pub from: f64,
    pub to: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SpacingDto {
    pub horizontal: bool,
    pub gap: f64,
    pub cross: f64,
    pub segments: Vec<SegmentDto>,
}

/// Alignment lines and equal-spacing indicators for the move in progress, in world units.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct SmartGuidesDto {
    pub guides: Vec<SmartGuideDto>,
    pub spacing: Vec<SpacingDto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct MeasurementDto {
    pub from_x: f64,
    pub from_y: f64,
    pub to_x: f64,
    pub to_y: f64,
    pub distance: f64,
}

impl From<SmartGuideSet> for SmartGuidesDto {
    fn from(s: SmartGuideSet) -> Self {
        Self {
            guides: s
                .guides
                .into_iter()
                .map(|g| SmartGuideDto { vertical: g.vertical, position: g.position, start: g.start, end: g.end })
                .collect(),
            spacing: s
                .spacing
                .into_iter()
                .map(|p| SpacingDto {
                    horizontal: p.horizontal,
                    gap: p.gap,
                    cross: p.cross,
                    segments: p.segments.into_iter().map(|(from, to)| SegmentDto { from, to }).collect(),
                })
                .collect(),
        }
    }
}

impl From<Measurement> for MeasurementDto {
    fn from(m: Measurement) -> Self {
        Self { from_x: m.from.x, from_y: m.from.y, to_x: m.to.x, to_y: m.to.y, distance: m.distance }
    }
}

/// Guides and snapper owned by the app core.
#[derive(Clone, Debug, Default)]
pub struct SmartState {
    guides: Vec<Guide>,
    snapper: Snapper,
}

impl SmartState {
    /// Replaces the guides the Snapper snaps to (Req 3.3). Non-finite positions are dropped.
    pub fn set_guides(&mut self, guides: &[GuideDto]) {
        self.guides = guides
            .iter()
            .filter(|g| g.position.is_finite())
            .map(|g| match g.axis {
                AxisDto::Vertical => Guide::Vertical(g.position),
                AxisDto::Horizontal => Guide::Horizontal(g.position),
            })
            .collect();
    }

    pub fn guides(&self) -> &[Guide] {
        &self.guides
    }

    /// Builds the snap context for a move of `select`'s selection.
    pub fn context(&self, graph: &SceneGraph, select: &SelectTool) -> SmartSnapContext {
        SmartSnapContext {
            guides: self.guides.clone(),
            others: snap_candidates(graph, select.selection()),
            snapper: self.snapper,
        }
    }

    /// Distances from the selection to the hovered Node (Req 3.5). Empty when there is no
    /// selection, the Node has no bounds or it is part of the selection.
    pub fn measure_to(&self, graph: &SceneGraph, select: &SelectTool, hover: NodeId) -> Vec<MeasurementDto> {
        if select.selection().iter().any(|s| graph.is_ancestor_or_self(*s, hover) || graph.is_ancestor_or_self(hover, *s)) {
            return Vec::new();
        }
        let (Some(from), Some(to)) =
            (select.live_selection_bounds(graph), lamina_editor::select::node_bounds(graph, hover))
        else {
            return Vec::new();
        };
        measure_rects(from, to)
    }
}

fn measure_rects(a: Rect, b: Rect) -> Vec<MeasurementDto> {
    measure(a, b).into_iter().map(Into::into).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guides_are_converted_and_non_finite_dropped() {
        let mut s = SmartState::default();
        s.set_guides(&[
            GuideDto { axis: AxisDto::Vertical, position: 5.0 },
            GuideDto { axis: AxisDto::Horizontal, position: f64::NAN },
            GuideDto { axis: AxisDto::Horizontal, position: 7.0 },
        ]);
        assert_eq!(s.guides(), &[Guide::Vertical(5.0), Guide::Horizontal(7.0)]);
    }
}
