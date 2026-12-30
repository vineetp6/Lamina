//! Variable-width stroke drawing (Req 13.2): the stroke is rebuilt as a filled outline from the
//! node's width profile every frame, so dragging a width point updates the stroke live.

use kurbo::BezPath;
use lamina_scene::lamina_geom::width::{variable_width_outline, WidthProfile};
use lamina_scene::Stroke;

/// Flattening tolerance in local units.
const TOLERANCE: f64 = 0.05;

/// Filled outline of path stroked with profile, using the stroke's cap, join and miter limit.
pub(crate) fn stroke_outline(path: &BezPath, profile: &WidthProfile, stroke: &Stroke) -> BezPath {
    variable_width_outline(path, profile, &stroke.outline_style(), TOLERANCE)
}
