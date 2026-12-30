//! Tauri commands for the Appearance Stack (Req 12). The logic is in `core::appearance`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::appearance::{AppearanceDto, AppearanceItemDto, OffsetPreviewDto};
use crate::dto::{JoinDto, NodeIdDto};
use crate::error::BridgeError;

/// Fills and strokes of a node, bottom first.
#[tauri::command]
#[specta::specta]
pub fn get_appearance(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<AppearanceDto, BridgeError> {
    state.with_core(&app, |c| c.get_appearance(id))
}

/// Replaces a node's fills and strokes (bottom first) in one history step.
#[tauri::command]
#[specta::specta]
pub fn set_appearance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    items: Vec<AppearanceItemDto>,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.set_appearance(id, &items))
}

/// Moves a stack item to a new paint position.
#[tauri::command]
#[specta::specta]
pub fn reorder_appearance_item(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    from: u32,
    to: u32,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.reorder_appearance_item(id, from, to))
}

/// Outline an Offset Path would create, without changing the document.
#[tauri::command]
#[specta::specta]
pub fn preview_offset_path(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    distance: f64,
    join: JoinDto,
    miter_limit: f64,
) -> Result<OffsetPreviewDto, BridgeError> {
    state.with_core(&app, |c| c.preview_offset_path(id, distance, join, miter_limit))
}

/// Creates the offset path as a new node above the original.
#[tauri::command]
#[specta::specta]
pub fn offset_path(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    distance: f64,
    join: JoinDto,
    miter_limit: f64,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.offset_path(id, distance, join, miter_limit))
}

/// Converts a node's appearance into plain paths that render the same.
#[tauri::command]
#[specta::specta]
pub fn expand_appearance(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.expand_appearance(id))
}
