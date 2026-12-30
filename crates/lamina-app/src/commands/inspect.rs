//! Tauri commands for Inspect Mode (Req 54). The logic is in `core::inspect`. Every command
//! except the three `annotation_*` ones only reads the document.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::inspect::{
    AnnotationDto, AnnotationEditDto, AnnotationKindDto, AnnotationStatusDto, InspectMeasureDto, InspectReportDto, PointPinDto,
};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Properties, Token paths, CSS, Tailwind, SVG, motion specs and spec pins of a node.
#[tauri::command]
#[specta::specta]
pub fn inspect_node(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<InspectReportDto, BridgeError> {
    state.with_core(&app, |c| c.inspect_node(id))
}

/// Distance redlines between the selected node and the node under the screen point `(x, y)`,
/// or that node's parent when `against_parent` is set.
#[tauri::command]
#[specta::specta]
pub fn inspect_measure(
    app: AppHandle,
    state: State<'_, AppState>,
    selected: NodeIdDto,
    x: f64,
    y: f64,
    against_parent: bool,
) -> Result<Option<InspectMeasureDto>, BridgeError> {
    state.with_core(&app, |c| c.inspect_measure(selected, x, y, against_parent))
}

/// Measurement pin between two points. `null` when a coordinate is not finite.
#[tauri::command]
#[specta::specta]
pub fn inspect_pin(app: AppHandle, state: State<'_, AppState>, ax: f64, ay: f64, bx: f64, by: f64) -> Result<Option<PointPinDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.inspect_pin(ax, ay, bx, by)))
}

/// Every spec pin of the document, with its world position.
#[tauri::command]
#[specta::specta]
pub fn inspect_annotations(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<AnnotationDto>, BridgeError> {
    state.with_core(&app, |c| c.inspect_annotations())
}

/// Adds a spec pin to a frame or node as one history step. Returns its id.
// Tauri command arguments are the flat IPC parameters (two injected, six from the UI); the
// bindings and UI call this with named arguments, so grouping them would only add a wrapper type.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
#[specta::specta]
pub fn annotation_add(
    app: AppHandle,
    state: State<'_, AppState>,
    anchor: NodeIdDto,
    kind: AnnotationKindDto,
    text: String,
    status: AnnotationStatusDto,
    offset_x: f64,
    offset_y: f64,
) -> Result<u32, BridgeError> {
    state.with_core(&app, |c| c.annotation_add(anchor, kind, text, status, offset_x, offset_y))
}

/// Edits a spec pin as one history step.
#[tauri::command]
#[specta::specta]
pub fn annotation_edit(app: AppHandle, state: State<'_, AppState>, edit: AnnotationEditDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.annotation_edit(edit))
}

/// Removes a spec pin as one history step.
#[tauri::command]
#[specta::specta]
pub fn annotation_remove(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.annotation_remove(id))
}
