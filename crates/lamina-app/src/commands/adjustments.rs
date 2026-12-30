//! Tauri commands for Adjustment Layers (Req 27). The logic is in `core::adjustments`.

use tauri::{AppHandle, State};

use super::AppState;
use crate::core::adjustments::AdjustmentDto;
use crate::dto::NodeIdDto;
use crate::error::BridgeError;

/// Neutral parameters for an adjustment type (`curves`, `levels`, `hue_saturation`, ...).
#[tauri::command]
#[specta::specta]
pub fn adjustment_default(app: AppHandle, state: State<'_, AppState>, name: String) -> Result<AdjustmentDto, BridgeError> {
    state.with_core(&app, |c| c.adjustment_default(&name))
}

/// Adds an adjustment on top of the first artboard. Returns its node.
#[tauri::command]
#[specta::specta]
pub fn adjustment_create(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    params: AdjustmentDto,
) -> Result<NodeIdDto, BridgeError> {
    state.with_core(&app, |c| c.adjustment_create(&name, params))
}

#[tauri::command]
#[specta::specta]
pub fn adjustment_get(app: AppHandle, state: State<'_, AppState>, id: NodeIdDto) -> Result<AdjustmentDto, BridgeError> {
    state.with_core(&app, |c| c.adjustment_get(id))
}

/// Replaces the parameters of an adjustment as one history step.
#[tauri::command]
#[specta::specta]
pub fn adjustment_set(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdDto,
    params: AdjustmentDto,
) -> Result<(), BridgeError> {
    state.with_core(&app, |c| c.adjustment_set(id, params))
}

/// Shows the native Open dialog for `.cube` files and imports the chosen LUT, into `target`
/// when given or as a new Color Lookup. Returns `null` when cancelled. A malformed file is an
/// error naming the offending line.
#[tauri::command]
#[specta::specta]
pub async fn adjustment_import_cube_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<NodeIdDto>,
) -> Result<Option<NodeIdDto>, BridgeError> {
    use tauri_plugin_dialog::DialogExt as _;
    let picked = app
        .dialog()
        .file()
        .add_filter("3D LUT", &["cube"])
        .blocking_pick_file()
        .and_then(|f| f.into_path().ok());
    match picked {
        Some(p) => state.with_core(&app, |c| c.adjustment_import_cube(&p.to_string_lossy(), target)).map(Some),
        None => Ok(None),
    }
}
