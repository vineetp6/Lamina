//! Tauri commands for the pixel selection tools and Quick Mask (Req 30). The logic is in
//! `core::selection`. Selections are view state, so none of these commands touch the undo history.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::selection::{SelectionOverlayDto, SelectionToolDto};
use crate::dto::InputEventDto;
use crate::error::BridgeError;

/// Chooses the selection tool and its settings.
#[tauri::command]
#[specta::specta]
pub fn selection_set_tool(
    app: AppHandle,
    state: State<'_, AppState>,
    tool: SelectionToolDto,
) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.selection_set_tool(tool)))
}

/// Sends a pointer or key event to the selection tool. Shift at the press adds to the selection
/// and Alt subtracts from it.
#[tauri::command]
#[specta::specta]
pub fn selection_input(
    app: AppHandle,
    state: State<'_, AppState>,
    event: InputEventDto,
) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| c.selection_input(&event))
}

/// Returns what the viewport draws for the selection.
#[tauri::command]
#[specta::specta]
pub fn selection_get(app: AppHandle, state: State<'_, AppState>) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.selection_overlay()))
}

/// Selects the whole target area.
#[tauri::command]
#[specta::specta]
pub fn selection_select_all(app: AppHandle, state: State<'_, AppState>) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| c.selection_select_all())
}

/// Removes the selection.
#[tauri::command]
#[specta::specta]
pub fn selection_clear(app: AppHandle, state: State<'_, AppState>) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.selection_clear()))
}

/// Swaps selected and unselected pixels.
#[tauri::command]
#[specta::specta]
pub fn selection_invert(app: AppHandle, state: State<'_, AppState>) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| c.selection_invert())
}

/// Softens the selection edge by the given radius in pixels.
#[tauri::command]
#[specta::specta]
pub fn selection_feather(
    app: AppHandle,
    state: State<'_, AppState>,
    radius: u32,
) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| c.selection_feather(radius))
}

/// Turns Quick Mask on or off.
#[tauri::command]
#[specta::specta]
pub fn selection_set_quick_mask(
    app: AppHandle,
    state: State<'_, AppState>,
    on: bool,
) -> Result<SelectionOverlayDto, BridgeError> {
    state.with_core(&app, |c| Ok(c.selection_set_quick_mask(on)))
}
