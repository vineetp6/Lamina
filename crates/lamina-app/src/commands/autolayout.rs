//! Tauri commands for auto-layout, pin constraints and breakpoints (Req 41, 42). The logic is in
//! `core::autolayout` and `core::constraints`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::autolayout::{AbsolutePinDto, AutoLayoutDto, AutoLayoutInfoDto, AxisSizingDto, GridCellDto, PinModesDto};
use crate::core::constraints::{BreakpointDto, FrameSizeDto, ResizePreviewDto};
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// The auto-layout settings of a node and its child settings, with the overflow flag.
#[tauri::command]
#[specta::specta]
pub fn autolayout_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<AutoLayoutInfoDto, BridgeError> {
    state.with_core(&app, |c| c.autolayout_get(id))
}

/// Sets the auto-layout of a frame, or removes it with null.
#[tauri::command]
#[specta::specta]
pub fn autolayout_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, layout: Option<AutoLayoutDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.autolayout_set(id, layout))
}

/// Sets how a child is sized in its auto-layout parent, and its grid cell.
#[tauri::command]
#[specta::specta]
pub fn child_sizing_set(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    width: AxisSizingDto,
    height: AxisSizingDto,
    cell: Option<GridCellDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.child_sizing_set(id, width, height, cell))
}

/// Takes a child out of the flow and pins it to its frame, or puts it back with null.
#[tauri::command]
#[specta::specta]
pub fn absolute_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, pin: Option<AbsolutePinDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.absolute_set(id, pin))
}

#[tauri::command]
#[specta::specta]
pub fn z_index_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, z_index: i32) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.z_index_set(id, z_index))
}

/// Sets the pin constraints of a node, or clears them with null.
#[tauri::command]
#[specta::specta]
pub fn pins_set(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, pin: Option<PinModesDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.pins_set(id, pin))
}

/// The document's breakpoints.
#[tauri::command]
#[specta::specta]
pub fn breakpoints_list(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<BreakpointDto>, BridgeError> {
    state.with_core(&app, |c| Ok(c.breakpoints_list()))
}

#[tauri::command]
#[specta::specta]
pub fn breakpoints_set(app: AppHandle, state: State<'_, AppState>, list: Vec<BreakpointDto>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.breakpoints_set(list))
}

/// The size of a frame.
#[tauri::command]
#[specta::specta]
pub fn frame_size_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<FrameSizeDto, BridgeError> {
    state.with_core(&app, |c| c.frame_size_get(id))
}

/// Shows a frame at a new size in the viewport, pins applied, without changing the document.
#[tauri::command]
#[specta::specta]
pub fn frame_resize_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    width: f64,
    height: f64,
) -> Result<ResizePreviewDto, BridgeError> {
    state.with_core(&app, |c| c.frame_resize_preview(id, width, height))
}

/// Drops the live resize preview.
#[tauri::command]
#[specta::specta]
pub fn frame_resize_cancel(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.frame_resize_cancel();
        Ok(())
    })
}

/// Resizes the frame for real as one undoable step.
#[tauri::command]
#[specta::specta]
pub fn frame_resize_commit(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, width: f64, height: f64) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.frame_resize_commit(id, width, height))
}

/// Resizes a frame to the width of a named breakpoint.
#[tauri::command]
#[specta::specta]
pub fn breakpoint_resize_to(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto, name: String) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.breakpoint_resize_to(id, &name))
}
