//! Tauri commands for Boolean and the Shape Builder (Req 10, 11). The logic is in
//! `core::shapebuilder`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::shapebuilder::{BooleanOpDto, ShapeBuilderStateDto};
use crate::dto::{InputEventDto, NodeIdDto};
use crate::error::BridgeError;

/// Applies a Boolean to the nodes as one undoable step. Non-destructive keeps the sources.
#[tauri::command]
#[specta::specta]
pub fn apply_boolean(
    app: AppHandle,
    state: State<'_, AppState>,
    op: BooleanOpDto,
    ids: Vec<NodeIdDto>,
    non_destructive: bool,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.apply_boolean(op, &ids, non_destructive))
}

/// Loads the selected shapes into the Shape Builder.
#[tauri::command]
#[specta::specta]
pub fn shape_builder_begin(app: AppHandle, state: State<'_, AppState>) -> Result<ShapeBuilderStateDto, BridgeError> {
    state.with_core(&app, |c| c.shape_builder_begin())
}

/// Sends a pointer or key event to the Shape Builder. Release applies one command.
#[tauri::command]
#[specta::specta]
pub fn shape_builder_event(
    app: AppHandle,
    state: State<'_, AppState>,
    event: InputEventDto,
) -> Result<ShapeBuilderStateDto, BridgeError> {
    state.with_core(&app, |c| c.shape_builder_event(&event))
}

/// Leaves the Shape Builder without changing the document.
#[tauri::command]
#[specta::specta]
pub fn shape_builder_end(app: AppHandle, state: State<'_, AppState>) -> Result<(), BridgeError> {
    state.with_core(&app, |c| {
        c.shape_builder_end();
        Ok(())
    })
}
