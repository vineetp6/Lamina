//! Tauri commands for Connectors, Sections and Wireframe Mode (Req 49). The logic is in
//! `core::connectors`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::connectors::{ConnectorAnchorDto, ConnectorDto, ConnectorStyleDto, SectionBoxDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// The frame, artboard or page under a world point and its nearest edge midpoint, for dragging
/// a connector end onto a frame. Null over empty canvas.
#[tauri::command]
#[specta::specta]
pub fn connector_anchor_at(app: AppHandle, state: State<'_, AppState>, x: f64, y: f64, tolerance: f64) -> Result<Option<ConnectorAnchorDto>, BridgeError> {
    state.with_core(&app, |c| c.connector_anchor_at(x, y, tolerance))
}

/// Joins two ends with a connector. Returns its id.
#[tauri::command]
#[specta::specta]
pub fn connector_create(
    app: AppHandle,
    state: State<'_, AppState>,
    from: ConnectorAnchorDto,
    to: ConnectorAnchorDto,
    style: ConnectorStyleDto,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.connector_create(from, to, style))
}

/// Re-attaches one or both ends of a connector. A null end is left as it is.
#[tauri::command]
#[specta::specta]
pub fn connector_set_ends(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    from: Option<ConnectorAnchorDto>,
    to: Option<ConnectorAnchorDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.connector_set_ends(id, from, to))
}

/// Sets the routing style, and the label and arrowheads when given.
#[tauri::command]
#[specta::specta]
pub fn connector_set_style(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    style: ConnectorStyleDto,
    label: Option<String>,
    arrow_start: Option<bool>,
    arrow_end: Option<bool>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.connector_set_style(id, style, label, arrow_start, arrow_end))
}

#[tauri::command]
#[specta::specta]
pub fn connectors_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<ConnectorDto>, BridgeError> {
    state.with_core(&app, |c| c.connectors_list())
}

/// Creates a labelled Section around `members`. Returns its id.
#[tauri::command]
#[specta::specta]
pub fn section_create(app: AppHandle, state: State<'_, AppState>, label: String, members: Vec<NodeIdDto>) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.section_create(label, members))
}

#[tauri::command]
#[specta::specta]
pub fn section_set_collapsed(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, collapsed: bool) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.section_set_collapsed(id, collapsed))
}

#[tauri::command]
#[specta::specta]
pub fn sections_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SectionBoxDto>, BridgeError> {
    state.with_core(&app, |c| c.sections_list())
}

/// Turns Wireframe Mode on or off. The document is not changed.
#[tauri::command]
#[specta::specta]
pub fn set_wireframe(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.set_wireframe(enabled);
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_wireframe(app: AppHandle, state: State<'_, AppState>) -> Result<bool, BridgeError> {
    state.with_core(&app, |c| Ok(c.wireframe()))
}